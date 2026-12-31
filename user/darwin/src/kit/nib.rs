//! Windows and menus as Interface Builder leaves them in a program (ADR-0581). A nib file is
//! an archive of objects, and of what is to be told to whom once they are there.

use alloc::{format, string::String, vec::Vec};
use core::ptr::{null, null_mut};

use super::{
    app,
    colour,
    control::control_of,
    layout, menu, view, window,
};
use crate::{
    draw::letters,
    found::{Held, archive, list, table, text},
    objc::{self, Does, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
};
use archive::{get, number_under as whole, real, rect, size, truth, words};
use wolfos_cocoa::{
    paint::Colour,
    shape::{Point, Rect, Size},
};

#[derive(Default)]
struct Nib {
    bytes: Held,
    bundle: Held,
}
keeps!(Nib);
/// A picture that a button has for what it is.
#[derive(Default)]
struct Source(Held);
keeps!(Source);

pub const CLASSES: &[Own] = &[
    Own { name: "NSNib", parent: "NSObject", keeps: keeping::<Nib>(), does: does! {
        "initWithNibNamed:bundle:" init_named; "initWithNibData:bundle:" init_data; "initWithContentsOfURL:" init_url; "instantiateWithOwner:topLevelObjects:" instantiate;
        "instantiateNibWithOwner:topLevelObjects:" instantiate; "initWithCoder:" init_kept;
    }, class_does: &[] },
    // Only files have these.
    Own { name: "NSCustomObject", parent: "NSObject", keeps: None, does: does! { "initWithCoder:" custom; }, class_does: &[] },
    Own { name: "NSClassSwapper", parent: "NSObject", keeps: None, does: does! { "initWithCoder:" swapped; }, class_does: &[] },
    Own { name: "NSCustomView", parent: "NSView", keeps: None, does: does! { "initWithCoder:" custom_view; }, class_does: &[] },
    Own { name: "NSWindowTemplate", parent: "NSObject", keeps: None, does: does! { "initWithCoder:" its_window; }, class_does: &[] },
    Own { name: "NSCustomResource", parent: "NSObject", keeps: None, does: does! { "initWithCoder:" resource; }, class_does: &[] },
    Own { name: "NSButtonImageSource", parent: "NSObject", keeps: keeping::<Source>(), does: does! { "initWithCoder:" source; }, class_does: &[] },
];
pub const ADDED: &[(&str, &[Does])] = &[
    ("NSObject", does! { "awakeFromNib" crate::block::nothing; "prepareForInterfaceBuilder" crate::block::nothing; }),
    ("NSBundle", does! { "loadNibNamed:owner:topLevelObjects:" load_named; "loadNibFile:externalNameTable:withZone:" load_file; }),
    ("+NSBundle", does! { "loadNibNamed:owner:" load_for; "loadNibFile:externalNameTable:withZone:" load_file; }),
    ("NSColor", does! { "initWithCoder:" read_colour; "encodeWithCoder:" write_colour; }),
    ("NSFont", does! { "initWithCoder:" read_font; "encodeWithCoder:" write_font; }),
    ("NSImage", does! { "initWithCoder:" read_image; }),
    ("NSBitmapImageRep", does! { "initWithCoder:" read_pixels; }),
    ("NSParagraphStyle", does! { "initWithCoder:" read_paragraph; }),
    ("NSResponder", does! { "initWithCoder:" archive::same_with; "encodeWithCoder:" view::say_no; }),
    ("NSView", does! { "initWithCoder:" read_view; }),
    ("NSControl", does! { "initWithCoder:" read_control; }),
    ("NSCell", does! { "initWithCoder:" read_cell; "encodeWithCoder:" view::say_no; }),
    ("NSProgressIndicator", does! { "initWithCoder:" read_bar; }),
    ("NSScrollView", does! { "initWithCoder:" read_scroll; }),
    ("NSClipView", does! { "initWithCoder:" read_clip; }),
    ("NSScroller", does! { "initWithCoder:" read_view; }),
    ("NSTableView", does! { "initWithCoder:" read_table; }),
    ("NSTableHeaderView", does! { "initWithCoder:" read_view; }),
    ("NSTableColumn", does! { "initWithCoder:" read_column; }),
    ("NSTextView", does! { "initWithCoder:" read_text; }),
    ("NSBox", does! { "initWithCoder:" read_box; }),
    ("NSSplitView", does! { "initWithCoder:" read_split; }),
    ("NSStackView", does! { "initWithCoder:" read_stack; }),
    ("NSTabView", does! { "initWithCoder:" read_tabs; }),
    ("NSTabViewItem", does! { "initWithCoder:" read_tab; }),
    ("NSMenu", does! { "initWithCoder:" read_menu; }),
    ("NSMenuItem", does! { "initWithCoder:" read_item; }),
    ("NSLayoutConstraint", does! { "initWithCoder:" read_rule; }),
    ("NSFormatter", does! { "initWithCoder:" read_format; }),
];

// Finding and loading them.

/// What a nib file has in it. Some are folders with a file for each version of the system.
fn read(path: &str) -> Option<Vec<u8>> {
    list::read_file(path).or_else(|| ["keyedobjects.nib", "runtime.nib"].iter().find_map(|file| list::read_file(&format!("{path}/{file}"))))
}
fn main_bundle() -> Id {
    send!(objc::class("NSBundle").cast(), "mainBundle")
}
fn find(bundle: Id, name: &str) -> Option<Vec<u8>> {
    let name = name.strip_suffix(".nib").unwrap_or(name);
    if name.starts_with('/') {
        return read(&format!("{name}.nib"));
    }
    let bundle = if bundle.is_null() { main_bundle() } else { bundle };
    let path = send!(bundle, "pathForResource:ofType:", text::make(name), text::make("nib"));
    if path.is_null() { None } else { read(&text::shown(path)) }
}
extern "C" fn init_named(object: Id, _: Sel, name: Id, bundle: Id) -> Id {
    match find(bundle, &text::shown(name)) {
        Some(bytes) => init_data(object, null(), list::data(bytes), bundle),
        None => {
            objc::release(object);
            null_mut()
        }
    }
}
extern "C" fn init_data(object: Id, _: Sel, data: Id, bundle: Id) -> Id {
    let it = kept::<Nib>(object);
    it.bytes.set(data);
    it.bundle.set(bundle);
    object
}
extern "C" fn init_url(object: Id, _: Sel, url: Id) -> Id {
    match read(&text::shown(send!(url, "path"))) {
        Some(bytes) => init_data(object, null(), list::data(bytes), null_mut()),
        None => {
            objc::release(object);
            null_mut()
        }
    }
}
/// One within another, as tables have them for their rows.
extern "C" fn init_kept(object: Id, _: Sel, coder: Id) -> Id {
    init_data(object, null(), get(coder, "NSNibFileData"), archive::bundle_of(coder))
}
extern "C" fn instantiate(object: Id, _: Sel, owner: Id, top: *mut Id) -> bool {
    let it = kept::<Nib>(object);
    make(&list::bytes_of(it.bytes.get()), it.bundle.get(), owner, top)
}
extern "C" fn load_named(bundle: Id, _: Sel, name: Id, owner: Id, top: *mut Id) -> bool {
    load(bundle, &text::shown(name), owner, top)
}
pub fn load(bundle: Id, name: &str, owner: Id, top: *mut Id) -> bool {
    match find(bundle, name) {
        Some(bytes) => make(&bytes, bundle, owner, top),
        None => {
            crate::say(&format!("there is no nib file named {name}"));
            false
        }
    }
}
/// From the bundle that the owner's class came with.
extern "C" fn load_for(_: Id, _: Sel, name: Id, owner: Id) -> bool {
    let bundle = if owner.is_null() { main_bundle() } else { send!(objc::class("NSBundle").cast(), "bundleForClass:", objc::class_of(owner)) };
    load(bundle, &text::shown(name), owner, null_mut())
}
extern "C" fn load_file(object: Id, _: Sel, path: Id, names: Id, _: usize) -> bool {
    let bundle = if objc::is_class(object) { null_mut() } else { object };
    let owner = if names.is_null() { names } else { send!(names, "objectForKey:", text::make("NSOwner")) };
    load(bundle, &text::shown(path), owner, null_mut())
}

/// Where an owner has what was made for it.
static KEPT: u8 = 0;

/// Make all there is in a file, tell each what it was to be told, and show the windows.
fn make(bytes: &[u8], bundle: Id, owner: Id, top: *mut Id) -> bool {
    let Some(coder) = archive::open(bytes) else {
        crate::say(if bytes.starts_with(b"NIBArchive") { "a nib file as newer Xcodes write them for iOS is not read here" } else { "a nib file that can't be read" });
        return false;
    };
    let Some(all) = archive::begin_nib(coder, bundle, owner) else {
        crate::say("a nib file without objects");
        return false;
    };
    objc::pooled(|| {
        let made: Vec<Id> = all.objects.iter().map(|&(n, _)| archive::object(coder, n)).collect();
        for tie in &all.ties {
            tell(coder, tie);
        }
        let mut woken = Vec::new();
        for &one in made.iter().chain(&[owner]) {
            if !one.is_null() && !woken.contains(&one) {
                woken.push(one);
                if objc::responds(one, sel!("awakeFromNib")) {
                    send!(one, "awakeFromNib"; ());
                }
            }
        }
        let firsts: Vec<Id> = made.iter().zip(&all.objects).filter(|(one, (_, first))| *first && !one.is_null() && **one != app::app() && **one != owner).map(|(one, _)| *one).collect();
        let firsts = list::make(&firsts);
        // They stay as long as who they were made for does; without one, for good.
        if owner.is_null() {
            if top.is_null() {
                objc::retain(firsts);
            }
        } else {
            let new = objc::autorelease(objc::new("NSMutableArray"));
            let old = objc::get_bound(owner, &raw const KEPT as usize);
            if !old.is_null() {
                send!(new, "addObjectsFromArray:", old; ());
            }
            send!(new, "addObjectsFromArray:", firsts; ());
            objc::set_bound(owner, &raw const KEPT as usize, new, 1);
        }
        if !top.is_null() {
            crate::raw::put(top, objc::retain(firsts));
        }
        for &one in &all.windows {
            let one = archive::object(coder, one);
            if objc::is_kind(one, objc::class("NSWindow")) {
                send!(one, "makeKeyAndOrderFront:", null_mut::<u8>(); ());
            }
        }
    });
    if !top.is_null() {
        objc::autorelease(crate::raw::get(top));
    }
    true
}
fn tell(coder: Id, tie: &archive::Tie) {
    let (from, to) = (archive::object(coder, tie.from), archive::object(coder, tie.to));
    match tie.kind.as_str() {
        "NSNibOutletConnector" => {
            if !from.is_null() {
                outlet(from, &tie.name, to);
            }
        }
        // The name is of what is sent, the first the control and the second who gets it.
        "NSNibControlConnector" => {
            if !from.is_null() {
                send!(from, "setAction:", objc::name(tie.name.as_bytes()); ());
                send!(from, "setTarget:", to; ());
            }
        }
        "NSNibBindingConnector" => {
            if !from.is_null() && !to.is_null() {
                let options = tie.options.map_or(null_mut(), |n| archive::object(coder, n));
                send!(from, "bind:toObject:withKeyPath:options:", text::make(&tie.name), to, text::make(&tie.path), options; ());
            }
        }
        "NSIBUserDefinedRuntimeAttributesConnector" => {
            let (keys, values) = (list::items(archive::object(coder, tie.to)), tie.options.map_or(Vec::new(), |n| list::items(archive::object(coder, n))));
            for (key, value) in keys.into_iter().zip(values) {
                send!(from, "setValue:forKeyPath:", value, key; ());
            }
        }
        "NSIBHelpConnector" => {
            if objc::responds(from, sel!("setToolTip:")) {
                send!(from, "setToolTip:", text::make(&tie.name); ());
            }
        }
        // What readers of the screen are told of others.
        _ => {}
    }
}
/// By what a class has for it, or the variable itself.
fn outlet(object: Id, name: &str, value: Id) {
    let class = objc::class_of(object);
    let mut letters = name.chars();
    let setter = letters.next().map_or(String::new(), |first| format!("set{}{}:", first.to_ascii_uppercase(), letters.as_str()));
    if objc::responds(object, objc::name(setter.as_bytes())) {
        return objc::set(object, objc::name(setter.as_bytes()), value);
    }
    let own = format!("_{name}");
    match [name, &own].iter().find_map(|name| objc::variable(class, name.as_bytes())) {
        Some(one) => crate::raw::put(object.wrapping_add(one.place()).cast(), objc::retain(value)),
        None => crate::say(&format!("{} has no outlet named {name}", objc::class_name(class))),
    }
}

/// What a program does whose windows are in such a file.
pub extern "C" fn main(_: i32, _: *const *const u8) -> i32 {
    let bundle = main_bundle();
    let told = |key: &str| {
        let value = send!(bundle, "objectForInfoDictionaryKey:", text::make(key));
        (!value.is_null()).then(|| text::shown(value))
    };
    let class = told("NSPrincipalClass").map_or(null_mut(), |name| objc::class(&name));
    let class = if class.is_null() { objc::class("NSApplication") } else { class };
    let app = send!(class.cast(), "sharedApplication");
    if let Some(name) = told("NSMainNibFile") {
        if !load(bundle, &name, app, null_mut()) {
            return 1;
        }
    } else if told("NSMainStoryboardFile").is_some() {
        crate::say(&format!("{}: its windows are in a storyboard, which is not read here", crate::found::program_name()));
        return 1;
    }
    send!(app, "run"; ());
    0
}

// What stands for something else in a file.

/// Instead of `object` there is `new` from now on, which is given.
fn instead(object: Id, coder: Id, new: Id) -> Id {
    archive::instead(coder, new);
    objc::release(object);
    new
}
/// A class of the program's, or what it is if there is none.
fn named(name: &str, or: &str) -> *mut objc::Class {
    // Swift's have their module before them.
    let class = objc::class(name);
    if !class.is_null() {
        return class;
    }
    crate::say(&format!("there is no class {name}, which a nib file has; it is {or} instead"));
    objc::class(or)
}
extern "C" fn custom(object: Id, _: Sel, coder: Id) -> Id {
    let name = words(coder, "NSClassName").unwrap_or_default();
    let new = match name.as_str() {
        // Whoever has the keyboard, which is known when something is sent.
        "FirstResponder" => null_mut(),
        "NSApplication" => objc::retain(send!(objc::class("NSApplication").cast(), "sharedApplication")),
        _ => {
            let class = named(&name, "NSObject");
            // The one of its kind, as the font panel is.
            if objc::class_name(class) == "NSFontManager" { objc::retain(send!(class.cast(), "sharedFontManager")) } else { send!(send!(class.cast(), "alloc"), "init") }
        }
    };
    instead(object, coder, new)
}
extern "C" fn swapped(object: Id, _: Sel, coder: Id) -> Id {
    let (name, own) = (words(coder, "NSClassName").unwrap_or_default(), words(coder, "NSOriginalClassName").unwrap_or_default());
    let new = send!(named(&name, &own).cast(), "alloc");
    instead(object, coder, new);
    let whole = send!(new, "initWithCoder:", coder);
    if whole != new {
        archive::instead(coder, whole);
    }
    whole
}
extern "C" fn custom_view(object: Id, _: Sel, coder: Id) -> Id {
    let class = named(&words(coder, "NSClassName").unwrap_or_default(), "NSView");
    let new = send!(send!(class.cast(), "alloc"), "initWithFrame:", frame(coder));
    instead(object, coder, new);
    if !new.is_null() {
        looks(new, coder);
        children(new, coder);
    }
    new
}
extern "C" fn resource(object: Id, _: Sel, coder: Id) -> Id {
    let name = get(coder, "NSResourceName");
    let mut found = null_mut();
    if words(coder, "NSClassName").as_deref() == Some("NSImage") && !name.is_null() {
        let bundle = archive::bundle_of(coder);
        if !bundle.is_null() && objc::responds(bundle, sel!("imageForResource:")) {
            found = send!(bundle, "imageForResource:", name);
        }
        if found.is_null() {
            found = send!(objc::class("NSImage").cast(), "imageNamed:", name);
        }
    }
    instead(object, coder, objc::retain(found))
}
extern "C" fn source(object: Id, _: Sel, coder: Id) -> Id {
    kept::<Source>(object).0.set(get(coder, "NSImageName"));
    object
}
extern "C" fn its_window(object: Id, _: Sel, coder: Id) -> Id {
    let flags = whole(coder, "NSWTFlags").unwrap_or(0);
    let style = whole(coder, "NSWindowStyleMask").unwrap_or(0) as usize;
    let class = named(&words(coder, "NSWindowClass").unwrap_or_default(), "NSWindow");
    let new = send!(send!(class.cast(), "alloc"), "initWithContentRect:styleMask:backing:defer:", rect(coder, "NSWindowRect").unwrap_or_default(), style, 2usize, true);
    instead(object, coder, new);
    if new.is_null() {
        return new;
    }
    send!(new, "setTitle:", get_or(coder, "NSWindowTitle", ""); ());
    let inside = get(coder, "NSWindowView");
    if !inside.is_null() {
        let size = window::size(new);
        send!(new, "setContentView:", inside; ());
        send!(inside, "setFrame:", Rect { at: Point::default(), size }; ());
    }
    for (key, set) in [("NSWindowContentMinSize", sel!("setContentMinSize:")), ("NSWindowContentMaxSize", sel!("setContentMaxSize:"))] {
        if let Some(size) = size(coder, key) {
            objc::set(new, set, size);
        }
    }
    send!(new, "setReleasedWhenClosed:", flags & 0x4000_0000 == 0; ());
    send!(new, "setHidesOnDeactivate:", flags & 0x8000_0000 != 0; ());
    let name = get(coder, "NSUserInterfaceItemIdentifier");
    if !name.is_null() {
        send!(new, "setIdentifier:", name; ());
    }
    new
}
fn get_or(coder: Id, key: &str, or: &str) -> Id {
    let found = get(coder, key);
    if found.is_null() { text::make(or) } else { found }
}

// Colours, fonts and pictures.

/// The numbers that stand in a row of bytes.
fn parts(coder: Id, key: &str) -> Vec<f64> {
    let bytes = get(coder, key);
    let bytes = if bytes.is_null() { Vec::new() } else { list::bytes_of(bytes) };
    String::from_utf8_lossy(&bytes).split(|c: char| c == ' ' || c == '\0').filter_map(|one| one.parse().ok()).collect()
}
fn its_colour(coder: Id) -> Option<Id> {
    let plain = |red, green, blue, alpha| Some(colour::make(Colour { red, green, blue, alpha }));
    match whole(coder, "NSColorSpace")? {
        1 | 2 => match parts(coder, "NSRGB")[..] {
            [red, green, blue] => plain(red, green, blue, 1.),
            [red, green, blue, alpha, ..] => plain(red, green, blue, alpha),
            _ => None,
        },
        3 | 4 => match parts(coder, "NSWhite")[..] {
            [white] => plain(white, white, white, 1.),
            [white, alpha, ..] => plain(white, white, white, alpha),
            _ => None,
        },
        5 => match parts(coder, "NSCMYK")[..] {
            [c, m, y, k, ..] => plain((1. - c) * (1. - k), (1. - m) * (1. - k), (1. - y) * (1. - k), 1.),
            _ => None,
        },
        6 => {
            let name = words(coder, "NSColorName")?;
            let class: Id = objc::class("NSColor").cast();
            let name = objc::name(name.as_bytes());
            if objc::responds(class, name) {
                return Some(objc::ask(class, name));
            }
            Some(get(coder, "NSColor")).filter(|it| !it.is_null())
        }
        _ => None,
    }
}
extern "C" fn read_colour(object: Id, _: Sel, coder: Id) -> Id {
    let found = its_colour(coder).unwrap_or_else(|| colour::of(0));
    objc::release(object);
    objc::retain(found)
}
extern "C" fn write_colour(object: Id, _: Sel, coder: Id) {
    let Colour { red, green, blue, alpha } = colour::colour(object);
    let words = format!("{red} {green} {blue} {alpha}\0");
    send!(coder, "encodeInt:forKey:", 1i32, text::make("NSColorSpace"); ());
    send!(coder, "encodeBytes:length:forKey:", words.as_ptr(), words.len(), text::make("NSRGB"); ());
}
extern "C" fn read_font(object: Id, _: Sel, coder: Id) -> Id {
    let (name, em) = (words(coder, "NSName").unwrap_or_default(), real(coder, "NSSize").filter(|&em| em > 0.).unwrap_or(13.));
    // 2072 is what the bold one of the system has.
    let bold = name.contains("Bold") || whole(coder, "NSfFlags") == Some(2072);
    let system = name.starts_with('.') || name.starts_with("LucidaGrande") || name.starts_with("HelveticaNeue");
    let found = if system { null_mut() } else { send!(objc::class("NSFont").cast(), "fontWithName:size:", text::make(&name), em) };
    let found = if found.is_null() { letters::font(wolfos_cocoa::letters::Look { em, bold, ..Default::default() }) } else { found };
    objc::release(object);
    objc::retain(found)
}
extern "C" fn write_font(object: Id, _: Sel, coder: Id) {
    send!(coder, "encodeObject:forKey:", send!(object, "fontName"), text::make("NSName"); ());
    send!(coder, "encodeDouble:forKey:", send!(object, "pointSize"; f64), text::make("NSSize"); ());
}
extern "C" fn read_image(object: Id, _: Sel, coder: Id) -> Id {
    // Several, each with what kind it is; the bytes of the first that has some.
    let several = list::nested(get(coder, "NSReps"));
    if let Some(one) = several.into_iter().flat_map(list::nested).find(|&one| objc::is_kind(one, objc::class("NSImageRep"))) {
        let new = send!(object, "initWithSize:", size(coder, "NSSize").unwrap_or_default());
        send!(new, "addRepresentation:", one; ());
        return new;
    }
    let bytes = get(coder, "NSTIFFRepresentation");
    if bytes.is_null() { send!(object, "initWithSize:", size(coder, "NSSize").unwrap_or_default()) } else { send!(object, "initWithData:", bytes) }
}
extern "C" fn read_pixels(object: Id, _: Sel, coder: Id) -> Id {
    send!(object, "initWithData:", get(coder, "NSTIFFRepresentation"))
}
extern "C" fn read_paragraph(object: Id, _: Sel, coder: Id) -> Id {
    let found = letters::paragraph(whole(coder, "NSAlignment").unwrap_or(4) as usize, whole(coder, "NSLineBreakMode").unwrap_or(0) as usize);
    objc::release(object);
    objc::retain(found)
}

// Views.

fn frame(coder: Id) -> Rect {
    rect(coder, "NSFrame").unwrap_or_else(|| Rect { at: Point::default(), size: size(coder, "NSFrameSize").unwrap_or_default() })
}
/// How each class of ours begins, which a program's has not said to be otherwise.
fn begin(object: Id, coder: Id) {
    let mut class = objc::class_of(object);
    while !crate::classes::all().any(|own| own.name == objc::class_name(class)) {
        class = crate::raw::get(class).parent;
    }
    objc::begin_as(class, object, frame(coder));
}
/// Where it is, and how it looks.
fn looks(object: Id, coder: Id) {
    let flags = whole(coder, "NSvFlags").unwrap_or(0);
    let it = view::view(object);
    it.mask.set(flags as usize & 0x3f);
    it.resizes.set(flags & 0x100 != 0);
    it.hidden.set(flags & 0x8000_0000 != 0);
    if let Some(tag) = whole(coder, "NSTag") {
        it.tag.set(tag as isize);
    }
    for (key, set) in [("NSReuseIdentifierKey", sel!("setIdentifier:")), ("NSToolTip", sel!("setToolTip:")), ("NSMenu", sel!("setMenu:"))] {
        let value = get(coder, key);
        if !value.is_null() && objc::responds(object, set) {
            objc::set(object, set, value);
        }
    }
    if truth(coder, "NSDoNotTranslateAutoresizingMask") {
        it.by_frame.set(false);
    }
    for (key, set) in [("NSHuggingPriority", &it.hug), ("NSAntiCompressionPriority", &it.resist)] {
        if let Some(Size { width, height }) = size(coder, key) {
            set[0].set(width as f32);
            set[1].set(height as f32);
        }
    }
}
/// What is in it, and how that is to be laid out.
fn children(object: Id, coder: Id) {
    for child in list::nested(get(coder, "NSSubviews")) {
        let at = view::view(child).frame.get();
        send!(object, "addSubview:", child; ());
        view::view(child).frame.set(at);
    }
    rules(object, coder);
}
fn rules(object: Id, coder: Id) {
    let all = get(coder, "NSViewConstraints");
    if !all.is_null() {
        send!(object, "addConstraints:", all; ());
    }
}
extern "C" fn read_view(object: Id, _: Sel, coder: Id) -> Id {
    begin(object, coder);
    looks(object, coder);
    let is_plain = !objc::is_kind(object, objc::class("NSControl"));
    if is_plain {
        children(object, coder);
    }
    object
}
extern "C" fn read_rule(object: Id, _: Sel, coder: Id) -> Id {
    let side = |new: &str, old: &str| whole(coder, new).or_else(|| whole(coder, old)).unwrap_or(0) as isize;
    let plus = real(coder, "NSConstantV2").or_else(|| real(coder, "NSConstant")).unwrap_or(0.);
    let new = layout::make(
        get(coder, "NSFirstItem"), side("NSFirstAttributeV2", "NSFirstAttribute"), whole(coder, "NSRelation").unwrap_or(0) as isize,
        get(coder, "NSSecondItem"), side("NSSecondAttributeV2", "NSSecondAttribute"), real(coder, "NSMultiplier").unwrap_or(1.), plus,
    );
    if let Some(priority) = real(coder, "NSPriority") {
        send!(new, "setPriority:", priority as f32; ());
    }
    let name = get(coder, "NSLayoutIdentifier");
    if !name.is_null() {
        send!(new, "setIdentifier:", name; ());
    }
    objc::release(object);
    objc::retain(new)
}

// Controls, and cells, which have most of what they look like.

extern "C" fn read_control(object: Id, _: Sel, coder: Id) -> Id {
    begin(object, coder);
    looks(object, coder);
    if let Some(on) = whole(coder, "NSEnabled") {
        send!(object, "setEnabled:", on != 0; ());
    }
    if objc::is_kind(object, objc::class("NSColorWell")) {
        let colour = get(coder, "NSColor");
        if !colour.is_null() {
            send!(object, "setColor:", colour; ());
        }
    }
    // It finds its control by itself.
    get(coder, "NSCell");
    if objc::is_kind(object, objc::class("NSTextField"))
        && let Some(wide) = real(coder, "NSPreferredMaxLayoutWidth")
    {
        send!(object, "setPreferredMaxLayoutWidth:", wide; ());
    }
    rules(object, coder);
    object
}
fn has(coder: Id, key: &str) -> Option<Id> {
    Some(get(coder, key)).filter(|it| !it.is_null())
}
extern "C" fn read_cell(object: Id, name: Sel, coder: Id) -> Id {
    let its_control = get(coder, "NSControlView");
    // A table has one for each column: that one is a control of its own.
    if its_control.is_null() || !super::control::be_cell_of(object, its_control) {
        super::control::cell_init(object, name);
    }
    let own = control_of(object);
    let is = |class: &str| objc::is_kind(own, objc::class(class));
    let (flags, more) = (whole(coder, "NSCellFlags").unwrap_or(0) as u32, whole(coder, "NSCellFlags2").unwrap_or(0) as u32);
    let support = has(coder, "NSSupport");
    if let Some(font) = support.filter(|&it| objc::is_kind(it, objc::class("NSFont"))) {
        send!(own, "setFont:", font; ());
    }
    send!(own, "setEnabled:", flags & 0x2000_0000 == 0; ());
    send!(own, "setContinuous:", flags & 0x0008_0000 != 0; ());
    send!(own, "setAlignment:", ((more & 0x1c00_0000) >> 26) as usize; ());
    send!(own, "setLineBreakMode:", (flags >> 12 & 7) as usize; ());
    send!(own, "setControlSize:", ((more & 0xe_0000) >> 17) as usize; ());
    if let Some(tag) = whole(coder, "NSTag") {
        send!(own, "setTag:", tag; ());
    }
    if let Some(format) = has(coder, "NSFormatter") {
        send!(own, "setFormatter:", format; ());
    }
    if let Some(name) = has(coder, "NSCellIdentifier") {
        send!(own, "setIdentifier:", name; ());
    }
    let content = has(coder, "NSContents");
    if is("NSPopUpButton") {
        button(own, coder, flags, more, support);
        pop_up(own, coder);
    } else if is("NSButton") {
        if let Some(title) = content {
            objc::set(own, if objc::is_kind(title, objc::class("NSAttributedString")) { sel!("setAttributedTitle:") } else { sel!("setTitle:") }, title);
        }
        button(own, coder, flags, more, support);
    } else if is("NSTextField") {
        field(own, coder, flags);
        if let Some(value) = content {
            objc::set(own, if objc::is_kind(value, objc::class("NSAttributedString")) { sel!("setAttributedStringValue:") } else { sel!("setObjectValue:") }, value);
        }
    } else if is("NSImageView") {
        if let Some(image) = content.filter(|&it| objc::is_kind(it, objc::class("NSImage"))) {
            send!(own, "setImage:", image; ());
        }
        send!(own, "setImageAlignment:", whole(coder, "NSAlign").unwrap_or(0); ());
        send!(own, "setImageScaling:", whole(coder, "NSScale").unwrap_or(0); ());
        send!(own, "setImageFrameStyle:", whole(coder, "NSStyle").unwrap_or(0); ());
    } else if is("NSSegmentedControl") {
        segments(own, coder);
    } else if is("NSSlider") || is("NSStepper") {
        for (key, set) in [
            ("NSMinValue", sel!("setMinValue:")), ("NSMaxValue", sel!("setMaxValue:")), ("NSIncrement", sel!("setIncrement:")), ("NSAltIncValue", sel!("setAltIncrementValue:")), ("NSValue", sel!("setDoubleValue:")),
        ] {
            if let Some(value) = real(coder, key).filter(|_| objc::responds(own, set)) {
                objc::set(own, set, value);
            }
        }
        if is("NSSlider") {
            send!(own, "setNumberOfTickMarks:", whole(coder, "NSNumberOfTickMarks").unwrap_or(0); ());
            send!(own, "setTickMarkPosition:", whole(coder, "NSTickMarkPosition").unwrap_or(0); ());
            send!(own, "setAllowsTickMarkValuesOnly:", truth(coder, "NSAllowsTickMarkValuesOnly"); ());
            let Size { width, height } = view::view(own).frame.get().size;
            send!(own, "setVertical:", truth(coder, "NSVertical") || height > width; ());
        } else {
            send!(own, "setValueWraps:", truth(coder, "NSValueWraps"); ());
        }
    } else if let Some(value) = content {
        send!(own, "setObjectValue:", value; ());
    }
    object
}
fn button(own: Id, coder: Id, flags: u32, more: u32, support: Option<Id>) {
    let (looks, second) = (whole(coder, "NSButtonFlags").unwrap_or(0) as u32, whole(coder, "NSButtonFlags2").unwrap_or(0) as u32);
    let named = |it: Option<Id>| it.filter(|&it| objc::is_kind(it, objc::class("NSButtonImageSource"))).map(|it| text::shown(kept::<Source>(it).0.get()));
    let image = has(coder, "NSNormalImage").or(support.filter(|&it| objc::is_kind(it, objc::class("NSImage"))));
    let other = has(coder, "NSAlternateImage");
    let mark = named(other).or_else(|| named(image)).unwrap_or_default();
    // What a click changes and what shows that it is on says what kind it is.
    let (while_down, when_on) = (looks >> 28 & 0xf, looks >> 24 & 0xf);
    let kind = match mark.as_str() {
        "NSSwitch" => 3usize,
        "NSRadioButton" => 4,
        _ if when_on & 0x4 != 0 || looks & 0x4000_0000 != 0 && while_down & 0x8 != 0 => 1,
        _ if when_on != 0 => 6,
        _ => 7,
    };
    send!(own, "setButtonType:", kind; ());
    send!(own, "setBordered:", looks & 0x0080_0000 != 0; ());
    send!(own, "setTransparent:", looks & 0x8000 != 0; ());
    send!(own, "setBezelStyle:", ((second & 7) | (second & 0x20) >> 2) as usize; ());
    if let Some(image) = image.filter(|&it| objc::is_kind(it, objc::class("NSImage"))) {
        send!(own, "setImage:", image; ());
        let place = if looks & 0x0040_0000 != 0 {
            [(0x0038_0000, 5usize), (0x0028_0000, 4), (0x0020_0000, 3), (0x0018_0000, 1)].into_iter().find(|(bits, _)| looks & 0x0038_0000 == *bits).map_or(1, |(_, place)| place)
        } else {
            [(0x0038_0000, 5), (0x0028_0000, 4), (0x0020_0000, 2), (0x0018_0000, 3)].into_iter().find(|(bits, _)| looks & 0x0038_0000 == *bits).map_or(1, |(_, place)| place)
        };
        let has_title = send!(send!(own, "title"), "length"; usize) != 0;
        send!(own, "setImagePosition:", if has_title { place } else { 1 }; ());
    }
    if let Some(image) = other.filter(|&it| objc::is_kind(it, objc::class("NSImage"))) {
        send!(own, "setAlternateImage:", image; ());
    }
    if let Some(title) = has(coder, "NSAlternateContents").filter(|&it| objc::is_kind(it, objc::class("NSString"))) {
        send!(own, "setAlternateTitle:", title; ());
    }
    if let Some(key) = has(coder, "NSKeyEquivalent").filter(|&it| objc::is_kind(it, objc::class("NSString"))) {
        send!(own, "setKeyEquivalent:", key; ());
        send!(own, "setKeyEquivalentModifierMask:", (second as usize) >> 8 << 8 & 0xffff_0000; ());
    }
    send!(own, "setAllowsMixedState:", more & 0x0100_0000 != 0; ());
    let mixed = whole(coder, "NSState").is_some_and(|state| state < 0);
    if kind != 7 {
        send!(own, "setState:", if mixed { -1isize } else { isize::from(flags & 0x8000_0000 != 0) }; ());
    }
}
fn pop_up(own: Id, coder: Id) {
    send!(own, "setPullsDown:", truth(coder, "NSPullDown"); ());
    if let Some(menu) = has(coder, "NSMenu") {
        send!(own, "setMenu:", menu; ());
        let count = send!(menu, "numberOfItems"; i64);
        let chosen = whole(coder, "NSSelectedIndex").unwrap_or_else(|| {
            let item = get(coder, "NSMenuItem");
            if item.is_null() { 0 } else { send!(menu, "indexOfItem:", item; i64) }
        });
        if (0..count).contains(&chosen) {
            send!(own, "selectItemAtIndex:", chosen; ());
        }
    }
}
fn field(own: Id, coder: Id, flags: u32) {
    send!(own, "setSelectable:", flags & 0x0020_0000 != 0; ());
    send!(own, "setEditable:", flags & 0x1000_0000 != 0; ());
    send!(own, "setBezeled:", flags & 0x0040_0000 != 0; ());
    send!(own, "setBordered:", flags & 0x0080_0000 != 0; ());
    send!(own, "setDrawsBackground:", truth(coder, "NSDrawsBackground"); ());
    send!(own, "setUsesSingleLineMode:", flags & 0x40 != 0; ());
    for (key, set) in [("NSTextColor", sel!("setTextColor:")), ("NSBackgroundColor", sel!("setBackgroundColor:"))] {
        if let Some(colour) = has(coder, key) {
            objc::set(own, set, colour);
        }
    }
    if let Some(words) = has(coder, "NSPlaceholderString") {
        let styled = objc::is_kind(words, objc::class("NSAttributedString"));
        objc::set(own, if styled { sel!("setPlaceholderAttributedString:") } else { sel!("setPlaceholderString:") }, words);
    }
    if objc::is_kind(own, objc::class("NSComboBox")) {
        send!(own, "setUsesDataSource:", truth(coder, "NSUsesDataSource"); ());
        send!(own, "setCompletes:", truth(coder, "NSCompletes"); ());
        if let Some(count) = whole(coder, "NSVisibleItemCount") {
            send!(own, "setNumberOfVisibleItems:", count; ());
        }
        if let Some(all) = has(coder, "NSPopUpListData") {
            send!(own, "addItemsWithObjectValues:", all; ());
        }
    }
}
fn segments(own: Id, coder: Id) {
    let all = archive::fields(coder, "NSSegmentImages");
    send!(own, "setSegmentCount:", all.len(); ());
    send!(own, "setTrackingMode:", whole(coder, "NSTrackingMode").unwrap_or(0); ());
    send!(own, "setSegmentStyle:", whole(coder, "NSSegmentStyle").unwrap_or(0); ());
    for (at, one) in all.iter().enumerate() {
        if let Some(label) = one.object(coder, "NSSegmentItemLabel") {
            send!(own, "setLabel:forSegment:", label, at; ());
        }
        if let Some(image) = one.object(coder, "NSSegmentItemImage") {
            send!(own, "setImage:forSegment:", image, at; ());
        }
        if let Some(menu) = one.object(coder, "NSSegmentItemMenu") {
            send!(own, "setMenu:forSegment:", menu, at; ());
        }
        send!(own, "setTag:forSegment:", one.whole("NSSegmentItemTag").unwrap_or(0), at; ());
        send!(own, "setWidth:forSegment:", one.real("NSSegmentItemWidth").unwrap_or(0.), at; ());
        send!(own, "setEnabled:forSegment:", one.whole("NSSegmentItemDisabled").unwrap_or(0) == 0, at; ());
        send!(own, "setSelected:forSegment:", one.whole("NSSegmentItemSelected").unwrap_or(0) != 0, at; ());
    }
}
extern "C" fn read_bar(object: Id, _: Sel, coder: Id) -> Id {
    begin(object, coder);
    looks(object, coder);
    let flags = whole(coder, "NSpiFlags").unwrap_or(0);
    send!(object, "setMinValue:", real(coder, "NSMinValue").unwrap_or(0.); ());
    send!(object, "setMaxValue:", real(coder, "NSMaxValue").unwrap_or(100.); ());
    send!(object, "setIndeterminate:", flags & 2 != 0; ());
    send!(object, "setStyle:", usize::from(flags & 0x1000 != 0); ());
    send!(object, "setDisplayedWhenStopped:", flags & 0x2000 == 0; ());
    send!(object, "setControlSize:", usize::from(flags & 0x100 != 0); ());
    rules(object, coder);
    object
}

// Those that have others in them.

extern "C" fn read_clip(object: Id, _: Sel, coder: Id) -> Id {
    begin(object, coder);
    looks(object, coder);
    if let Some(colour) = has(coder, "NSBGColor") {
        send!(object, "setBackgroundColor:", colour; ());
    }
    send!(object, "setDrawsBackground:", whole(coder, "NScvFlags").unwrap_or(4) & 4 != 0; ());
    if let Some(inside) = has(coder, "NSDocView") {
        send!(object, "setDocumentView:", inside; ());
    }
    rules(object, coder);
    object
}
extern "C" fn read_scroll(object: Id, _: Sel, coder: Id) -> Id {
    begin(object, coder);
    looks(object, coder);
    let flags = whole(coder, "NSsFlags").unwrap_or(0);
    send!(object, "setBorderType:", (flags & 3) as usize; ());
    send!(object, "setHasVerticalScroller:", flags & 0x10 != 0; ());
    send!(object, "setHasHorizontalScroller:", flags & 0x20 != 0; ());
    send!(object, "setAutohidesScrollers:", flags & 0x200 != 0; ());
    if let Some(clip) = has(coder, "NSContentView") {
        send!(object, "setContentView:", clip; ());
        // A table says it itself what stands above it.
        let inside = send!(clip, "documentView");
        if !inside.is_null() {
            let draws = send!(clip, "drawsBackground"; bool);
            send!(object, "setDocumentView:", inside; ());
            send!(object, "setDrawsBackground:", draws; ());
        }
    }
    rules(object, coder);
    send!(object, "tile"; ());
    object
}
extern "C" fn read_table(object: Id, _: Sel, coder: Id) -> Id {
    begin(object, coder);
    looks(object, coder);
    let flags = whole(coder, "NSTvFlags").unwrap_or(0);
    send!(object, "setAllowsColumnReordering:", flags & 0x8000_0000 != 0; ());
    send!(object, "setAllowsColumnResizing:", flags & 0x4000_0000 != 0; ());
    send!(object, "setAllowsEmptySelection:", flags & 0x1000_0000 != 0; ());
    send!(object, "setAllowsMultipleSelection:", flags & 0x0800_0000 != 0; ());
    send!(object, "setAllowsColumnSelection:", flags & 0x0400_0000 != 0; ());
    send!(object, "setUsesAlternatingRowBackgroundColors:", flags & 0x0080_0000 != 0; ());
    if let Some(high) = real(coder, "NSRowHeight") {
        send!(object, "setRowHeight:", high; ());
    }
    if let (Some(width), Some(height)) = (real(coder, "NSIntercellSpacingWidth"), real(coder, "NSIntercellSpacingHeight")) {
        send!(object, "setIntercellSpacing:", Size { width, height }; ());
    }
    for (key, set) in [("NSBackgroundColor", sel!("setBackgroundColor:")), ("NSGridColor", sel!("setGridColor:"))] {
        if let Some(colour) = has(coder, key) {
            objc::set(object, set, colour);
        }
    }
    send!(object, "setGridStyleMask:", whole(coder, "NSGridStyleMask").unwrap_or(0) as usize; ());
    for column in list::nested(get(coder, "NSTableColumns")) {
        send!(object, "addTableColumn:", column; ());
    }
    // One without titles says so by having none.
    if get(coder, "NSHeaderView").is_null() {
        send!(object, "setHeaderView:", null_mut::<u8>(); ());
    }
    if let Some(kinds) = has(coder, "NSTableViewArchivedReusableViewsKey") {
        for (name, nib) in table::pairs(kinds) {
            send!(object, "registerNib:forIdentifier:", nib, name; ());
        }
    }
    if let Some(style) = whole(coder, "NSTableViewSelectionHighlightStyle") {
        send!(object, "setSelectionHighlightStyle:", style; ());
    }
    rules(object, coder);
    object
}
extern "C" fn read_column(object: Id, _: Sel, coder: Id) -> Id {
    let new = send!(object, "initWithIdentifier:", get_or(coder, "NSIdentifier", ""));
    for (key, set) in [("NSMinWidth", sel!("setMinWidth:")), ("NSMaxWidth", sel!("setMaxWidth:")), ("NSWidth", sel!("setWidth:"))] {
        if let Some(wide) = real(coder, key) {
            objc::set(new, set, wide);
        }
    }
    send!(new, "setHidden:", truth(coder, "NSHidden"); ());
    send!(new, "setEditable:", truth(coder, "NSIsEditable"); ());
    send!(new, "setResizingMask:", whole(coder, "NSResizingMask").unwrap_or(3) as usize; ());
    if let Some(cell) = has(coder, "NSHeaderCell") {
        let title = send!(cell, "stringValue");
        send!(new, "setTitle:", title; ());
    }
    if let Some(cell) = has(coder, "NSDataCell") {
        send!(new, "setDataCell:", cell; ());
    }
    if let Some(order) = has(coder, "NSSortDescriptorPrototype") {
        send!(new, "setSortDescriptorPrototype:", order; ());
    }
    new
}
extern "C" fn read_text(object: Id, _: Sel, coder: Id) -> Id {
    begin(object, coder);
    looks(object, coder);
    if let Some(words) = archive::far(coder, &["NSTextContainer", "NSLayoutManager", "NSTextStorage"]) {
        send!(send!(object, "textStorage"), "setAttributedString:", words; ());
    }
    if let Some(flags) = archive::far_whole(coder, &["NSSharedData"], "NSFlags") {
        send!(object, "setSelectable:", flags & 2 != 0; ());
        send!(object, "setEditable:", flags & 1 != 0; ());
        send!(object, "setRichText:", flags & 4 != 0; ());
    }
    if let Some(most) = size(coder, "NSMaxSize") {
        send!(object, "setMaxSize:", most; ());
    }
    if let Some(least) = size(coder, "NSMinize") {
        send!(object, "setMinSize:", least; ());
    }
    rules(object, coder);
    object
}
extern "C" fn read_box(object: Id, _: Sel, coder: Id) -> Id {
    begin(object, coder);
    looks(object, coder);
    send!(object, "setBoxType:", whole(coder, "NSBoxType").unwrap_or(0); ());
    send!(object, "setBorderType:", whole(coder, "NSBorderType").unwrap_or(0); ());
    send!(object, "setTitlePosition:", whole(coder, "NSTitlePosition").unwrap_or(0); ());
    send!(object, "setTransparent:", truth(coder, "NSTransparent"); ());
    if let Some(cell) = has(coder, "NSTitleCell") {
        send!(object, "setTitle:", send!(cell, "stringValue"); ());
        send!(object, "setTitleFont:", send!(cell, "font"); ());
    }
    if let Some(edges) = size(coder, "NSOffsets") {
        send!(object, "setContentViewMargins:", edges; ());
    }
    for (key, set) in [("NSFillColor2", sel!("setFillColor:")), ("NSBorderColor2", sel!("setBorderColor:"))] {
        if let Some(colour) = has(coder, key) {
            objc::set(object, set, colour);
        }
    }
    for (key, set) in [("NSBorderWidth2", sel!("setBorderWidth:")), ("NSCornerRadius2", sel!("setCornerRadius:"))] {
        if let Some(wide) = real(coder, key) {
            objc::set(object, set, wide);
        }
    }
    if let Some(inside) = has(coder, "NSContentView") {
        let at = view::view(inside).frame.get();
        send!(object, "setContentView:", inside; ());
        view::view(inside).frame.set(at);
    }
    rules(object, coder);
    object
}
extern "C" fn read_split(object: Id, _: Sel, coder: Id) -> Id {
    begin(object, coder);
    looks(object, coder);
    send!(object, "setVertical:", truth(coder, "NSIsVertical"); ());
    send!(object, "setDividerStyle:", whole(coder, "NSDividerStyle").unwrap_or(1); ());
    children(object, coder);
    // Each came as wide as it is to be.
    for child in list::nested(get(coder, "NSSubviews")) {
        let at = frame_of(coder, child);
        view::view(child).frame.set(at);
    }
    object
}
/// Where a child was said to be, whatever its parent made of that.
fn frame_of(coder: Id, child: Id) -> Rect {
    archive::said_of(coder, child, "NSFrame").and_then(|words| archive::rect_in(&words)).or_else(|| archive::said_of(coder, child, "NSFrameSize").and_then(|words| archive::size_in(&words)).map(|size| Rect { at: Point::default(), size })).unwrap_or_else(|| view::view(child).frame.get())
}
extern "C" fn read_stack(object: Id, _: Sel, coder: Id) -> Id {
    begin(object, coder);
    looks(object, coder);
    for (key, set) in [("NSStackViewOrientation", sel!("setOrientation:")), ("NSStackViewAlignment", sel!("setAlignment:")), ("NSStackViewdistribution", sel!("setDistribution:"))] {
        if let Some(value) = whole(coder, key) {
            objc::set(object, set, value);
        }
    }
    if let Some(gap) = real(coder, "NSStackViewSpacing") {
        send!(object, "setSpacing:", gap; ());
    }
    // Its own are in three lists, for the begin, the middle and the end.
    let mut all: Vec<Id> = ["NSStackViewBeginningContainer", "NSStackViewMiddleContainer", "NSStackViewEndContainer"].iter().flat_map(|key| archive::far(coder, &[key, "NSStackViewContainerNonDroppedViews"]).map_or(Vec::new(), list::items)).collect();
    if all.is_empty() {
        all = list::nested(get(coder, "NSSubviews")).into_iter().filter(|&one| objc::is_kind(one, objc::class("NSView"))).collect();
    }
    for one in all {
        send!(object, "addArrangedSubview:", one; ());
    }
    rules(object, coder);
    object
}
extern "C" fn read_tabs(object: Id, _: Sel, coder: Id) -> Id {
    begin(object, coder);
    looks(object, coder);
    let flags = whole(coder, "NSTvFlags").unwrap_or(0);
    send!(object, "setTabViewType:", (flags & 7) as usize; ());
    if let Some(font) = has(coder, "NSFont") {
        send!(object, "setFont:", font; ());
    }
    for one in list::nested(get(coder, "NSTabViewItems")) {
        send!(object, "addTabViewItem:", one; ());
    }
    if let Some(chosen) = has(coder, "NSSelectedTabViewItem") {
        send!(object, "selectTabViewItem:", chosen; ());
    }
    rules(object, coder);
    object
}
extern "C" fn read_tab(object: Id, _: Sel, coder: Id) -> Id {
    let new = send!(object, "initWithIdentifier:", get(coder, "NSIdentifier"));
    send!(new, "setLabel:", get_or(coder, "NSLabel", ""); ());
    if let Some(inside) = has(coder, "NSView") {
        send!(new, "setView:", inside; ());
    }
    new
}

// Menus.

extern "C" fn read_menu(object: Id, _: Sel, coder: Id) -> Id {
    let new = send!(object, "initWithTitle:", get_or(coder, "NSTitle", ""));
    for one in list::nested(get(coder, "NSMenuItems")) {
        send!(new, "addItem:", one; ());
    }
    if truth(coder, "NSNoAutoenable") {
        send!(new, "setAutoenablesItems:", false; ());
    }
    let set = match words(coder, "NSName").unwrap_or_default().as_str() {
        "_NSMainMenu" => sel!("setMainMenu:"),
        "_NSServicesMenu" => sel!("setServicesMenu:"),
        "_NSWindowsMenu" => sel!("setWindowsMenu:"),
        "_NSHelpMenu" => sel!("setHelpMenu:"),
        _ => return new,
    };
    objc::set(send!(objc::class("NSApplication").cast(), "sharedApplication"), set, new);
    new
}
extern "C" fn read_item(object: Id, _: Sel, coder: Id) -> Id {
    if truth(coder, "NSIsSeparator") {
        let line = send!(objc::class("NSMenuItem").cast(), "separatorItem");
        return instead(object, coder, objc::retain(line));
    }
    // What a menu's button does with its items is not said here.
    let action = words(coder, "NSAction").filter(|name| !name.starts_with('_') && name != "submenuAction:");
    let action = action.map_or(null(), |name| objc::name(name.as_bytes()));
    let new = send!(object, "initWithTitle:action:keyEquivalent:", get_or(coder, "NSTitle", ""), action, get_or(coder, "NSKeyEquiv", ""));
    send!(new, "setKeyEquivalentModifierMask:", whole(coder, "NSKeyEquivModMask").unwrap_or(0) as usize; ());
    if !action.is_null()
        && let Some(target) = has(coder, "NSTarget")
    {
        send!(new, "setTarget:", target; ());
    }
    send!(new, "setEnabled:", !truth(coder, "NSIsDisabled"); ());
    send!(new, "setHidden:", truth(coder, "NSIsHidden"); ());
    send!(new, "setAlternate:", truth(coder, "NSIsAlternate"); ());
    menu::set_state(new, whole(coder, "NSState").unwrap_or(0) as isize);
    send!(new, "setTag:", whole(coder, "NSTag").unwrap_or(0); ());
    send!(new, "setIndentationLevel:", whole(coder, "NSIndent").unwrap_or(0); ());
    for (key, set) in [
        ("NSSubmenu", sel!("setSubmenu:")), ("NSAttributedTitle", sel!("setAttributedTitle:")), ("NSImage", sel!("setImage:")), ("NSToolTip", sel!("setToolTip:")), ("NSRepObject", sel!("setRepresentedObject:")),
        ("NSUserInterfaceItemIdentifier", sel!("setIdentifier:")),
    ] {
        if let Some(value) = has(coder, key) {
            objc::set(new, set, value);
        }
    }
    new
}
/// What a formatter was set to stands by the names it has for that.
extern "C" fn read_format(object: Id, _: Sel, coder: Id) -> Id {
    let new = send!(object, "init");
    if let Some(all) = has(coder, "NS.attributes") {
        for (key, value) in table::pairs(all) {
            let name = text::shown(key);
            let mut letters = name.chars();
            let setter = letters.next().map_or(String::new(), |first| format!("set{}{}:", first.to_ascii_uppercase(), letters.as_str()));
            if objc::responds(new, objc::name(setter.as_bytes())) {
                send!(new, "setValue:forKey:", value, key; ());
            }
        }
    }
    if let Some(format) = has(coder, "NS.positiveformat").or_else(|| has(coder, "NS.format")) {
        let set = if objc::responds(new, sel!("setPositiveFormat:")) { sel!("setPositiveFormat:") } else { sel!("setDateFormat:") };
        if objc::responds(new, set) && send!(format, "length"; usize) != 0 {
            objc::set(new, set, format);
        }
    }
    new
}
