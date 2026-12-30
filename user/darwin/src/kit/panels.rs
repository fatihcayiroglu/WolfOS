//! Windows that ask: a message, a file, a colour, a font. They are made of the
//! same views as a program's own.

use alloc::{format, string::String, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use super::{
    Main, app,
    control::{button_with, paint},
    event,
    event::flag,
    look, things,
    things::Side,
    view,
    view::{bounds_of, place_of, redraw},
};
use crate::{
    block,
    folder,
    found::{Held, address, list, note, number, one_for_all, program_name, text},
    graph,
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
};
use wolfos_cocoa::{
    paint::Colour,
    shape::{Point, Rect, Size},
    text::{letter, lines},
};

#[derive(Default)]
struct Alert {
    message: Held,
    info: Held,
    style: Cell<usize>,
    buttons: RefCell<Vec<Id>>,
    window: Held,
    more: Held,
    never: Held,
    asks_never: Cell<bool>,
    /// Who is told, and how.
    done: Held,
    delegate: Cell<usize>,
    does: Cell<usize>,
    with: Cell<usize>,
    /// It is a sheet, so nobody waits for `runModal`.
    apart: Cell<bool>,
}
keeps!(Alert);
#[derive(Default)]
struct Files {
    folder: RefCell<String>,
    all: RefCell<Vec<(String, bool)>>,
    chosen: RefCell<Vec<usize>>,
    list: Cell<usize>,
    name: Cell<usize>,
    place: Cell<usize>,
    ok: Cell<usize>,
    opens: Cell<bool>,
    no_files: Cell<bool>,
    folders: Cell<bool>,
    several: Cell<bool>,
    hidden: Cell<bool>,
    others: Cell<bool>,
    types: Held,
    done: Held,
    apart: Cell<bool>,
    given: RefCell<Vec<String>>,
}
keeps!(Files);
#[derive(Default)]
struct Colours {
    /// Around, how much of it, how light, how much it covers.
    now: Cell<[f64; 4]>,
    wells: RefCell<Vec<usize>>,
    target: Cell<usize>,
    action: Cell<usize>,
    alpha: Cell<bool>,
    /// The field for the numbers.
    word: Cell<usize>,
    part: Cell<usize>,
}
keeps!(Colours);
#[derive(Default)]
struct Fonts {
    target: Cell<usize>,
    action: Cell<usize>,
    chosen: Held,
}
keeps!(Fonts);
#[derive(Default)]
struct FontParts {
    family: Cell<usize>,
    bold: Cell<usize>,
    slanted: Cell<usize>,
    size: Cell<usize>,
    shown: Cell<usize>,
}
keeps!(FontParts);

pub const CLASSES: &[Own] = &[
    Own { name: "NSAlert", parent: "NSObject", keeps: keeping::<Alert>(), does: does! {
        "messageText" alert_message; "setMessageText:" alert_set_message; "informativeText" alert_info; "setInformativeText:" alert_set_info; "alertStyle" alert_style;
        "setAlertStyle:" alert_set_style; "addButtonWithTitle:" alert_add; "buttons" alert_buttons; "window" alert_window; "runModal" alert_run; "accessoryView" alert_more;
        "setAccessoryView:" alert_set_more; "showsSuppressionButton" alert_asks_never; "setShowsSuppressionButton:" alert_set_asks_never; "suppressionButton" alert_never; "layout" alert_layout;
        "beginSheetModalForWindow:completionHandler:" alert_begin; "beginSheetModalForWindow:modalDelegate:didEndSelector:contextInfo:" alert_begin_old; "wolfosPressed:" alert_pressed;
        "setShowsHelp:" super::ignored; "setHelpAnchor:" super::ignored; "setIcon:" super::ignored; "setDelegate:" super::ignored; "dealloc" alert_end;
    }, class_does: does! { "alertWithError:" alert_of_error; } },
    Own { name: "WolfOSSign", parent: "NSView", keeps: None, does: does! { "drawRect:" sign_draw; }, class_does: &[] },
    Own { name: "NSSavePanel", parent: "NSPanel", keeps: keeping::<Files>(), does: does! {
        "init" files_init; "runModal" files_run; "beginSheetModalForWindow:completionHandler:" files_begin_in; "beginWithCompletionHandler:" files_begin; "ok:" files_ok; "cancel:" files_cancel;
        "performClose:" files_cancel; "cancelOperation:" files_cancel; "URL" files_url; "filename" files_name; "directoryURL" files_folder; "setDirectoryURL:" files_set_folder;
        "nameFieldStringValue" files_word; "setNameFieldStringValue:" files_set_word; "allowedFileTypes" files_types; "setAllowedFileTypes:" files_set_types;
        "allowsOtherFileTypes" files_others; "setAllowsOtherFileTypes:" files_set_others; "showsHiddenFiles" files_hidden; "setShowsHiddenFiles:" files_set_hidden; "setPrompt:" files_set_prompt;
        "setMessage:" super::ignored; "setNameFieldLabel:" super::ignored; "setCanCreateDirectories:" super::ignored; "canCreateDirectories" super::no; "setExtensionHidden:" super::ignored;
        "setCanSelectHiddenExtension:" super::ignored; "setTreatsFilePackagesAsDirectories:" super::ignored; "setAccessoryView:" files_no_more; "validateVisibleColumns" block::nothing;
        "wolfosUp:" files_up; "wolfosHome:" files_home; "isExpanded" super::yes; "setDelegate:" super::ignored;
    }, class_does: does! { "savePanel" files_new; } },
    Own { name: "NSOpenPanel", parent: "NSSavePanel", keeps: None, does: does! {
        "URLs" files_urls; "filenames" files_names; "canChooseFiles" files_may; "setCanChooseFiles:" files_set_may; "canChooseDirectories" files_folders;
        "setCanChooseDirectories:" files_set_folders; "allowsMultipleSelection" files_several; "setAllowsMultipleSelection:" files_set_several; "setResolvesAliases:" super::ignored;
        "resolvesAliases" super::yes;
    }, class_does: does! { "openPanel" files_new; } },
    Own { name: "WolfOSFiles", parent: "NSView", keeps: None, does: does! {
        "isFlipped" super::yes; "acceptsFirstResponder" super::yes; "drawRect:" rows_draw; "mouseDown:" rows_press; "keyDown:" rows_key;
    }, class_does: &[] },
    Own { name: "NSColorPanel", parent: "NSPanel", keeps: keeping::<Colours>(), does: does! {
        "init" colours_init; "color" colours_colour; "setColor:" colours_set; "alpha" colours_alpha; "showsAlpha" colours_shows; "setShowsAlpha:" colours_set_shows; "setTarget:" colours_set_target;
        "setAction:" colours_set_action; "setMode:" super::ignored; "mode" colours_mode; "setContinuous:" super::ignored; "isContinuous" super::yes; "setAccessoryView:" super::ignored;
        "attachColorList:" super::ignored; "wolfosWord:" colours_word;
    }, class_does: does! {
        "sharedColorPanel" colours_shared; "sharedColorPanelExists" super::yes; "setPickerMask:" super::ignored; "setPickerMode:" super::ignored;
    } },
    Own { name: "WolfOSColours", parent: "NSView", keeps: None, does: does! { "isFlipped" super::yes; "drawRect:" field_draw; "mouseDown:" field_press; }, class_does: &[] },
    Own { name: "NSFontPanel", parent: "NSPanel", keeps: keeping::<FontParts>(), does: does! {
        "init" fonts_init; "setPanelFont:isMultiple:" fonts_show; "panelConvertFont:" fonts_convert; "isEnabled" super::yes; "setEnabled:" super::ignored; "reloadDefaultFontFamilies" block::nothing;
        "setAccessoryView:" super::ignored; "wolfosChanged:" fonts_changed;
    }, class_does: does! { "sharedFontPanel" fonts_shared; "sharedFontPanelExists" super::yes; } },
    Own { name: "NSFontManager", parent: "NSObject", keeps: keeping::<Fonts>(), does: does! {
        "target" manager_target; "setTarget:" manager_set_target; "action" manager_action; "setAction:" manager_set_action; "selectedFont" manager_font; "setSelectedFont:isMultiple:" manager_set_font;
        "isMultiple" super::no; "fontPanel:" manager_panel; "orderFrontFontPanel:" manager_open; "convertFont:" manager_convert; "convertFont:toSize:" manager_size;
        "convertFont:toFamily:" manager_family; "convertFont:toHaveTrait:" manager_have; "convertFont:toNotHaveTrait:" manager_have_not; "traitsOfFont:" manager_traits; "weightOfFont:" manager_weight;
        "availableFontFamilies" manager_families; "availableFonts" manager_fonts; "availableMembersOfFontFamily:" manager_members; "fontWithFamily:traits:weight:size:" manager_find;
        "setEnabled:" super::ignored; "isEnabled" super::yes; "localizedNameForFamily:face:" manager_same; "sendAction" manager_send;
    }, class_does: does! { "sharedFontManager" manager; "setFontPanelFactory:" set_factory; "setFontManagerFactory:" super::ignored; } },
];

fn make(class: &str, frame: Rect) -> Id {
    objc::autorelease(send!(send!(objc::class(class).cast::<u8>(), "alloc"), "initWithFrame:", frame))
}
fn put(parent: Id, child: Id, frame: Rect, mask: usize) -> Id {
    send!(child, "setFrame:", frame; ());
    send!(child, "setAutoresizingMask:", mask; ());
    send!(parent, "addSubview:", child; ());
    child
}
fn label(text: &str) -> Id {
    send!(objc::class("NSTextField").cast::<u8>(), "labelWithString:", text::make(text))
}
fn content(window: Id) -> Id {
    send!(window, "contentView")
}
/// A window of ours: it stays when it is closed.
fn begin(window: Id, title: &str, size: Size, style: usize) -> Id {
    let window = send!(window, "initWithContentRect:styleMask:backing:defer:", Rect { at: Point::default(), size }, style, 2usize, false);
    send!(window, "setReleasedWhenClosed:", false; ());
    send!(window, "setTitle:", text::make(title); ());
    send!(window, "center"; ());
    window
}
const STILL: usize = 0;
const WIDE: usize = 2;
const BELOW: usize = 32;
const ABOVE: usize = 8;
const HIGH: usize = 16;
const RIGHT: usize = 1;

// A message.

const TEXT: f64 = 320.;
fn alert(object: Id) -> &'static Alert {
    kept::<Alert>(object)
}
extern "C" fn alert_end(object: Id, name: Sel) {
    let window = alert(object).window.get();
    if !window.is_null() {
        send!(window, "orderOut:", null_mut::<u8>(); ());
    }
    for one in alert(object).buttons.take() {
        send!(one, "setTarget:", null_mut::<u8>(); ());
        objc::release(one);
    }
    objc::plain_dealloc(object, name);
}
extern "C" fn alert_of_error(_: Id, name: Sel, error: Id) -> Id {
    let new = objc::autorelease(objc::new("NSAlert"));
    alert_set_message(new, name, send!(error, "localizedDescription"));
    new
}
extern "C" fn alert_message(object: Id, _: Sel) -> Id {
    alert(object).message.get()
}
extern "C" fn alert_set_message(object: Id, _: Sel, text: Id) {
    alert(object).message.set_copy(text);
}
extern "C" fn alert_info(object: Id, _: Sel) -> Id {
    alert(object).info.get()
}
extern "C" fn alert_set_info(object: Id, _: Sel, text: Id) {
    alert(object).info.set_copy(text);
}
extern "C" fn alert_style(object: Id, _: Sel) -> usize {
    alert(object).style.get()
}
extern "C" fn alert_set_style(object: Id, _: Sel, style: usize) {
    alert(object).style.set(style);
}
extern "C" fn alert_more(object: Id, _: Sel) -> Id {
    alert(object).more.get()
}
extern "C" fn alert_set_more(object: Id, _: Sel, view: Id) {
    alert(object).more.set(view);
}
extern "C" fn alert_asks_never(object: Id, _: Sel) -> bool {
    alert(object).asks_never.get()
}
extern "C" fn alert_set_asks_never(object: Id, _: Sel, on: bool) {
    alert(object).asks_never.set(on);
}
extern "C" fn alert_never(object: Id, _: Sel) -> Id {
    let kept = alert(object);
    if kept.never.get().is_null() {
        kept.never.set(button_with(text::make("Do not show this message again"), null_mut(), core::ptr::null(), 3));
    }
    kept.never.get()
}
extern "C" fn alert_add(object: Id, _: Sel, title: Id) -> Id {
    let new = button_with(title, object, sel!("wolfosPressed:"), 7);
    let shown = text::shown(title);
    let count = alert(object).buttons.borrow().len();
    send!(new, "setTag:", 1000 + count as i64; ());
    let key = if count == 0 { "\r" } else if shown == "Cancel" { "\u{1b}" } else { "" };
    send!(new, "setKeyEquivalent:", text::make(key); ());
    alert(object).buttons.borrow_mut().push(objc::retain(new));
    new
}
extern "C" fn alert_buttons(object: Id, _: Sel) -> Id {
    let all = alert(object).buttons.borrow().clone();
    list::make(&all)
}
extern "C" fn alert_window(object: Id, _: Sel) -> Id {
    let kept = alert(object);
    if kept.window.get().is_null() {
        let new = send!(objc::class("NSPanel").cast::<u8>(), "alloc");
        kept.window.set(objc::autorelease(begin(new, &program_name(), Size { width: TEXT + 92., height: 100. }, 1)));
    }
    kept.window.get()
}
/// A text on as many lines as it needs.
fn wrapped(text: Id, font: Id, wide: f64) -> (Id, f64) {
    let units = text::units(text);
    let new: Id = send!(objc::class("NSTextField").cast::<u8>(), "wrappingLabelWithString:", text);
    send!(new, "setFont:", font; ());
    let count = lines(&units, wide - 4., |at| things::advance(font, letter(&units, at).0)).len();
    let (up, down) = things::height_of(font);
    (new, if units.is_empty() { 0. } else { libm::ceil(count as f64 * (up + down)) })
}
extern "C" fn alert_layout(object: Id, name: Sel) {
    let kept = alert(object);
    if kept.buttons.borrow().is_empty() {
        alert_add(object, name, text::make("OK"));
    }
    let window = alert_window(object, name);
    let inside = make("NSView", Rect::default());
    let (message, message_height) = wrapped(kept.message.get(), things::new_font(13., true, false, false), TEXT);
    let (info, info_height) = wrapped(kept.info.get(), things::new_font(12., false, false, false), TEXT);
    let more = kept.more.get();
    let more_size = if more.is_null() { Size::default() } else { view::frame_of(more).size };
    let gap = |height: f64| if height > 0. { height + 10. } else { 0. };
    let never = if kept.asks_never.get() { 22. } else { 0. };
    let above = (gap(message_height) + gap(info_height) + gap(more_size.height) + gap(never)).max(46.);
    let size = Size { width: TEXT + 92., height: above + 66. };
    send!(window, "setContentSize:", size; ());
    send!(window, "setContentView:", inside; ());
    let sign = make("WolfOSSign", Rect::default());
    send!(sign, "setTag:", kept.style.get() as i64; ());
    put(inside, sign, Rect::new(18., size.height - 18. - 40., 40., 40.), STILL);
    let mut top = size.height - 18.;
    let mut next = |view: Id, wide: f64, height: f64| {
        if height > 0. {
            put(inside, view, Rect::new(72., top - height, wide, height), STILL);
            top -= height + 10.;
        }
    };
    next(message, TEXT, message_height);
    next(info, TEXT, info_height);
    if !more.is_null() {
        next(more, more_size.width, more_size.height);
    }
    if never > 0. {
        next(alert_never(object, name), TEXT, never);
    }
    let mut right = size.width - 16.;
    for one in kept.buttons.borrow().clone() {
        let wide = view::wants(one).width.max(80.);
        put(inside, one, Rect::new(right - wide, 14., wide, 28.), STILL);
        right -= wide + 8.;
    }
    if let Some(&first) = kept.buttons.borrow().first() {
        send!(window, "makeFirstResponder:", first; bool);
    }
    send!(window, "center"; ());
}
extern "C" fn alert_run(object: Id, name: Sel) -> i64 {
    alert_layout(object, name);
    alert(object).apart.set(false);
    let window = alert_window(object, name);
    let answer = send!(app::shared(), "runModalForWindow:", window; i64);
    send!(window, "orderOut:", null_mut::<u8>(); ());
    answer
}
fn alert_show(object: Id, name: Sel) {
    alert_layout(object, name);
    alert(object).apart.set(true);
    // It is there until it is answered.
    objc::retain(object);
    send!(alert_window(object, name), "makeKeyAndOrderFront:", object; ());
}
extern "C" fn alert_begin(object: Id, name: Sel, _: Id, done: Id) {
    alert(object).done.set_copy(done);
    alert_show(object, name);
}
extern "C" fn alert_begin_old(object: Id, name: Sel, _: Id, delegate: Id, does: Sel, with: usize) {
    let kept = alert(object);
    kept.done.set(null_mut());
    kept.delegate.set(delegate as usize);
    kept.does.set(does as usize);
    kept.with.set(with);
    alert_show(object, name);
}
extern "C" fn alert_pressed(object: Id, name: Sel, button: Id) {
    let answer = send!(button, "tag"; i64);
    let kept = alert(object);
    if !kept.apart.replace(false) {
        send!(app::shared(), "stopModalWithCode:", answer; ());
        return;
    }
    send!(alert_window(object, name), "orderOut:", null_mut::<u8>(); ());
    let (done, delegate, does) = (kept.done.get(), kept.delegate.replace(0) as Id, kept.does.get() as Sel);
    if !done.is_null() {
        block::call_with(done, answer as usize);
    } else if objc::responds(delegate, does)
        && let Some(does_it) = objc::find(objc::class_of(delegate), does)
    {
        // SAFETY: that is how AppKit says such a method looks.
        let does_it: extern "C" fn(Id, Sel, Id, i64, usize) = unsafe { core::mem::transmute(does_it) };
        does_it(delegate, does, object, answer, kept.with.get());
    }
    objc::autorelease(object);
}
extern "C" fn sign_draw(object: Id, _: Sel, _: Rect) {
    let room = bounds_of(object);
    let (sign, colour) = match send!(object, "tag"; i64) {
        1 => ("i", look::ACCENT),
        2 => ("!", 0xc0392b),
        _ => ("!", 0xd08a1f),
    };
    paint(|to| to.fill_round(room, room.size.width / 2., Colour::of(colour)));
    things::draw_in(&sign.encode_utf16().collect::<Vec<_>>(), things::new_font(24., true, false, false), room, Side::Middle, false, Colour::of(look::PAPER));
}
/// Who made the program is not known to us, but its name is.
pub extern "C" fn about(_: Id, name: Sel, _: Id) {
    let new = objc::autorelease(objc::new("NSAlert"));
    alert_set_style(new, name, 1);
    alert_set_message(new, name, text::make(&program_name()));
    alert_set_info(new, name, text::make("A program for macOS, run by WolfDarwin."));
    alert_begin(new, name, null_mut(), null_mut());
}

// A file.

const ROW: f64 = 24.;
fn files(object: Id) -> &'static Files {
    kept::<Files>(object)
}
extern "C" fn files_new(class: Id, _: Sel) -> Id {
    objc::autorelease(send!(send!(class, "alloc"), "init"))
}
extern "C" fn files_init(object: Id, name: Sel) -> Id {
    let opens = objc::is_kind(object, objc::class("NSOpenPanel"));
    let object = begin(object, if opens { "Open" } else { "Save" }, Size { width: 520., height: 380. }, 9);
    let (kept, inside) = (files(object), content(object));
    kept.opens.set(opens);
    let button = |title: &str, does: Sel| button_with(text::make(title), object, does, 7);
    put(inside, button("Up", sel!("wolfosUp:")), Rect::new(14., 340., 60., 28.), ABOVE);
    put(inside, button("Home", sel!("wolfosHome:")), Rect::new(80., 340., 70., 28.), ABOVE);
    kept.place.set(put(inside, label(""), Rect::new(160., 344., 346., 20.), WIDE | ABOVE) as usize);
    let below = if opens { 54. } else { 90. };
    let scroll = make("NSScrollView", Rect::default());
    send!(scroll, "setHasVerticalScroller:", true; ());
    send!(scroll, "setAutohidesScrollers:", true; ());
    send!(scroll, "setBorderType:", 1usize; ());
    put(inside, scroll, Rect::new(14., below, 492., 330. - below), WIDE | HIGH);
    let rows = make("WolfOSFiles", Rect::new(0., 0., 490., 10.));
    send!(rows, "setAutoresizingMask:", WIDE; ());
    send!(scroll, "setDocumentView:", rows; ());
    kept.list.set(rows as usize);
    if !opens {
        put(inside, label("Name:"), Rect::new(14., 56., 50., 20.), BELOW);
        let field = make("NSTextField", Rect::default());
        kept.name.set(put(inside, field, Rect::new(68., 53., 438., 26.), WIDE | BELOW) as usize);
        send!(object, "setInitialFirstResponder:", field; ());
    }
    let ok = button(if opens { "Open" } else { "Save" }, sel!("ok:"));
    send!(ok, "setKeyEquivalent:", text::make("\r"); ());
    kept.ok.set(put(inside, ok, Rect::new(416., 14., 90., 28.), RIGHT | BELOW) as usize);
    let cancel = button("Cancel", sel!("cancel:"));
    send!(cancel, "setKeyEquivalent:", text::make("\u{1b}"); ());
    put(inside, cancel, Rect::new(318., 14., 90., 28.), RIGHT | BELOW);
    files_home(object, name, null_mut());
    object
}
fn go_to(object: Id, folder: &str) {
    let kept = files(object);
    let Some(mut all) = folder::names(folder) else {
        let alert = objc::autorelease(objc::new("NSAlert"));
        alert_set_message(alert, sel!("setMessageText:"), text::make(&format!("“{folder}” can not be opened.")));
        alert_run(alert, sel!("runModal"));
        return;
    };
    let types: Vec<String> = if kept.types.get().is_null() { Vec::new() } else { list::items(kept.types.get()).into_iter().map(|one| text::shown(one).to_lowercase()).collect() };
    all.retain(|(name, is_folder)| {
        let fits = types.is_empty() || name.rsplit_once('.').is_some_and(|(_, end)| types.contains(&end.to_lowercase()));
        (kept.hidden.get() || !name.starts_with('.')) && (*is_folder || (fits && !kept.no_files.get()))
    });
    all.sort_by_key(|(name, folder)| (!folder, name.to_lowercase()));
    let height = all.len() as f64 * ROW;
    *kept.folder.borrow_mut() = folder.into();
    *kept.all.borrow_mut() = all;
    kept.chosen.borrow_mut().clear();
    send!(kept.place.get() as Id, "setStringValue:", text::make(folder); ());
    let rows = kept.list.get() as Id;
    send!(rows, "setFrameSize:", Size { width: view::frame_of(rows).size.width, height: height.max(1.) }; ());
    send!(rows, "scrollPoint:", Point::default(); ());
    redraw(rows);
}
fn joined(folder: &str, name: &str) -> String {
    if name.starts_with('/') { name.into() } else { format!("{}/{name}", folder.trim_end_matches('/')) }
}
extern "C" fn files_up(object: Id, _: Sel, _: Id) {
    let now = files(object).folder.borrow().clone();
    if let Some((above, _)) = now.trim_end_matches('/').rsplit_once('/') {
        go_to(object, if above.is_empty() { "/" } else { above });
    }
}
extern "C" fn files_home(object: Id, _: Sel, _: Id) {
    go_to(object, &text::home());
}
fn files_end(object: Id, answer: i64) {
    let kept = files(object);
    send!(object, "orderOut:", null_mut::<u8>(); ());
    if kept.apart.replace(false) {
        let done = objc::autorelease(objc::retain(kept.done.get()));
        kept.done.set(null_mut());
        if !done.is_null() {
            block::call_with(done, answer as usize);
        }
    } else {
        send!(app::shared(), "stopModalWithCode:", answer; ());
    }
}
extern "C" fn files_cancel(object: Id, _: Sel, _: Id) {
    files(object).given.borrow_mut().clear();
    files_end(object, 0);
}
extern "C" fn files_ok(object: Id, _: Sel, _: Id) {
    let kept = files(object);
    let folder = kept.folder.borrow().clone();
    let chosen: Vec<(String, bool)> = {
        let all = kept.all.borrow();
        kept.chosen.borrow().iter().filter_map(|&n| all.get(n).cloned()).collect()
    };
    if kept.opens.get() {
        let given: Vec<String> = match chosen.as_slice() {
            [] if kept.folders.get() => [folder].to_vec(),
            [] => return,
            // A folder one may not have is gone into.
            [(name, true)] if !kept.folders.get() => return go_to(object, &joined(&folder, name)),
            all => all.iter().filter(|one| !one.1 || kept.folders.get()).map(|one| joined(&folder, &one.0)).collect(),
        };
        *kept.given.borrow_mut() = given;
        return files_end(object, 1);
    }
    let mut name = text::shown(send!(kept.name.get() as Id, "stringValue"));
    if name.trim().is_empty() {
        return;
    }
    let mut path = joined(&folder, &name);
    if address::kind(&path) == Some(true) {
        send!(kept.name.get() as Id, "setStringValue:", text::make(""); ());
        return go_to(object, &path);
    }
    let types = kept.types.get();
    if !types.is_null() && !kept.others.get() {
        let types: Vec<String> = list::items(types).into_iter().map(text::shown).collect();
        let has = name.rsplit_once('.').is_some_and(|(_, end)| types.iter().any(|one| one.eq_ignore_ascii_case(end)));
        if let (false, Some(first)) = (has, types.first()) {
            name = format!("{name}.{first}");
            path = joined(&folder, &name);
        }
    }
    if address::kind(&path).is_some() {
        let alert = objc::autorelease(objc::new("NSAlert"));
        alert_set_message(alert, sel!("setMessageText:"), text::make(&format!("“{name}” is there already. Replace it?")));
        alert_set_info(alert, sel!("setInformativeText:"), text::make("What is in it now will be lost."));
        alert_add(alert, sel!("addButtonWithTitle:"), text::make("Cancel"));
        alert_add(alert, sel!("addButtonWithTitle:"), text::make("Replace"));
        if alert_run(alert, sel!("runModal")) != 1001 {
            return;
        }
    }
    *kept.given.borrow_mut() = [path].to_vec();
    files_end(object, 1);
}
extern "C" fn files_run(object: Id, _: Sel) -> i64 {
    files(object).apart.set(false);
    send!(app::shared(), "runModalForWindow:", object; i64)
}
extern "C" fn files_begin(object: Id, _: Sel, done: Id) {
    let kept = files(object);
    kept.done.set_copy(done);
    kept.apart.set(true);
    send!(object, "makeKeyAndOrderFront:", null_mut::<u8>(); ());
}
extern "C" fn files_begin_in(object: Id, name: Sel, _: Id, done: Id) {
    files_begin(object, name, done);
}
extern "C" fn files_url(object: Id, _: Sel) -> Id {
    files(object).given.borrow().first().map_or(null_mut(), |path| address::of_file(path))
}
extern "C" fn files_name(object: Id, _: Sel) -> Id {
    files(object).given.borrow().first().map_or(null_mut(), |path| text::make(path))
}
extern "C" fn files_urls(object: Id, _: Sel) -> Id {
    let all: Vec<Id> = files(object).given.borrow().iter().map(|path| address::of_file(path)).collect();
    list::make(&all)
}
extern "C" fn files_names(object: Id, _: Sel) -> Id {
    let all: Vec<Id> = files(object).given.borrow().iter().map(|path| text::make(path)).collect();
    list::make(&all)
}
extern "C" fn files_folder(object: Id, _: Sel) -> Id {
    address::of_file(&files(object).folder.borrow())
}
extern "C" fn files_set_folder(object: Id, _: Sel, url: Id) {
    if !url.is_null() {
        go_to(object, &address::path_in(url));
    }
}
extern "C" fn files_word(object: Id, _: Sel) -> Id {
    let field = files(object).name.get() as Id;
    if field.is_null() { text::make("") } else { send!(field, "stringValue") }
}
extern "C" fn files_set_word(object: Id, _: Sel, word: Id) {
    let field = files(object).name.get() as Id;
    if !field.is_null() {
        send!(field, "setStringValue:", word; ());
    }
}
extern "C" fn files_set_prompt(object: Id, _: Sel, title: Id) {
    send!(files(object).ok.get() as Id, "setTitle:", title; ());
}
extern "C" fn files_no_more(_: Id, _: Sel, view: Id) {
    if !view.is_null() {
        crate::say("a panel for files does not show views of the program's own");
    }
}
/// Look again at what there is to show.
fn files_again(object: Id) {
    let now = files(object).folder.borrow().clone();
    go_to(object, &now);
}
extern "C" fn files_types(object: Id, _: Sel) -> Id {
    files(object).types.get()
}
extern "C" fn files_set_types(object: Id, _: Sel, types: Id) {
    files(object).types.set_copy(types);
    files_again(object);
}
extern "C" fn files_may(object: Id, _: Sel) -> bool {
    !files(object).no_files.get()
}
extern "C" fn files_set_may(object: Id, _: Sel, on: bool) {
    files(object).no_files.set(!on);
    files_again(object);
}
extern "C" fn files_hidden(object: Id, _: Sel) -> bool {
    files(object).hidden.get()
}
extern "C" fn files_set_hidden(object: Id, _: Sel, on: bool) {
    files(object).hidden.set(on);
    files_again(object);
}
macro_rules! truths {
    ($($get:ident $set:ident $part:ident;)*) => { $(
        extern "C" fn $get(object: Id, _: Sel) -> bool {
            files(object).$part.get()
        }
        extern "C" fn $set(object: Id, _: Sel, on: bool) {
            files(object).$part.set(on);
        }
    )* };
}
truths! {
    files_folders files_set_folders folders;
    files_several files_set_several several;
    files_others files_set_others others;
}

fn panel_of(view: Id) -> Id {
    view::of(view).window.get()
}
extern "C" fn rows_draw(object: Id, _: Sel, part: Rect) {
    let kept = files(panel_of(object));
    let font = things::new_font(13., false, false, false);
    let (all, chosen, room) = (kept.all.borrow(), kept.chosen.borrow(), bounds_of(object));
    let first = (part.at.y / ROW).max(0.) as usize;
    for (n, (name, folder)) in all.iter().enumerate().skip(first).take((part.size.height / ROW) as usize + 2) {
        let row = Rect::new(room.at.x, n as f64 * ROW, room.size.width, ROW);
        let lit = chosen.contains(&n);
        paint(|to| {
            if lit {
                to.fill_round(row.within(3., 1.), 4., Colour::of(look::CHOSEN));
            }
            let sign = Rect::new(row.at.x + 10., row.at.y + 6., 16., 12.);
            if *folder {
                to.fill_round(Rect::new(sign.at.x, sign.at.y - 2., 8., 5.), 1.5, Colour::of(look::ACCENT));
                to.fill_round(sign, 2., Colour::of(look::ACCENT));
            } else {
                to.frame(Rect::new(sign.at.x + 2., sign.at.y - 1., 11., 14.), 1.5, 1.2, Colour::of(look::FAINT));
            }
        });
        things::draw_in(&name.encode_utf16().collect::<Vec<_>>(), font, Rect::new(row.at.x + 34., row.at.y, row.size.width - 40., ROW), Side::Left, true, Colour::of(look::INK));
    }
}
fn choose(panel: Id, n: usize, more: bool) {
    let kept = files(panel);
    {
        let mut chosen = kept.chosen.borrow_mut();
        if more && kept.several.get() {
            if chosen.contains(&n) {
                chosen.retain(|&one| one != n);
            } else {
                chosen.push(n);
            }
        } else {
            *chosen = [n].to_vec();
        }
    }
    let one = kept.all.borrow().get(n).cloned();
    if let Some((name, false)) = one {
        files_set_word(panel, core::ptr::null(), text::make(&name));
    }
    let rows = kept.list.get() as Id;
    send!(rows, "scrollRectToVisible:", Rect::new(0., n as f64 * ROW, 1., ROW); bool);
    redraw(rows);
}
extern "C" fn rows_press(object: Id, _: Sel, event: Id) {
    let panel = panel_of(object);
    let at = place_of(object, event);
    let n = (at.y / ROW).max(0.) as usize;
    let count = files(panel).all.borrow().len();
    if n >= count {
        return;
    }
    let what = event::of(event);
    choose(panel, n, what.flags.get() & flag::COMMAND != 0);
    if what.clicks.get() == 2 {
        enter(panel, n);
    }
}
/// A folder is gone into, a file is taken.
fn enter(panel: Id, n: usize) {
    let one = files(panel).all.borrow().get(n).cloned();
    match one {
        Some((name, true)) => {
            let folder = files(panel).folder.borrow().clone();
            go_to(panel, &joined(&folder, &name));
        }
        Some(_) => send!(panel, "ok:", null_mut::<u8>(); ()),
        None => {}
    }
}
extern "C" fn rows_key(object: Id, name: Sel, event: Id) {
    let panel = panel_of(object);
    let count = files(panel).all.borrow().len();
    let now = files(panel).chosen.borrow().last().copied();
    match event::units(event).first() {
        Some(0xf700) if count > 0 => choose(panel, now.map_or(count - 1, |n| n.saturating_sub(1)), false),
        Some(0xf701) if count > 0 => choose(panel, now.map_or(0, |n| (n + 1).min(count - 1)), false),
        Some(0x0d | 3) if now.is_some() => enter(panel, now.unwrap_or(0)),
        Some(8 | 0x7f) => files_up(panel, name, null_mut()),
        _ => view::pass(object, name, event),
    }
}

// A colour.

fn colours() -> Id {
    one_for_all!("NSColorPanel")
}
fn picker(panel: Id) -> &'static Colours {
    kept::<Colours>(panel)
}
extern "C" fn colours_shared(_: Id, _: Sel) -> Id {
    colours()
}
extern "C" fn colours_init(object: Id, _: Sel) -> Id {
    let object = begin(object, "Colour", Size { width: 280., height: 260. }, 3);
    let kept = picker(object);
    kept.now.set([0., 0., 1., 1.]);
    let inside = content(object);
    kept.part.set(put(inside, make("WolfOSColours", Rect::default()), Rect::new(0., 46., 280., 214.), STILL) as usize);
    put(inside, label("#"), Rect::new(14., 15., 12., 20.), STILL);
    let field = make("NSTextField", Rect::default());
    send!(field, "setTarget:", object; ());
    send!(field, "setAction:", sel!("wolfosWord:"); ());
    kept.word.set(put(inside, field, Rect::new(28., 12., 110., 26.), STILL) as usize);
    colours_tell(object);
    object
}
pub extern "C" fn show_colours(_: Id, _: Sel, _: Id) {
    send!(colours(), "makeKeyAndOrderFront:", null_mut::<u8>(); ());
}
fn to_colour([around, much, light, alpha]: [f64; 4]) -> Colour {
    let part = |n: f64| {
        let k = libm::fmod(n + around * 6., 6.);
        light - light * much * k.min(4. - k).clamp(0., 1.)
    };
    Colour::new(part(5.), part(3.), part(1.), alpha)
}
fn from_colour(colour: Colour, before: [f64; 4]) -> [f64; 4] {
    let (r, g, b) = (colour.red, colour.green, colour.blue);
    let (most, least) = (r.max(g).max(b), r.min(g).min(b));
    let far = most - least;
    if far <= 0. {
        // Grey is at every place around: it stays where it was.
        return [before[0], 0., most, colour.alpha];
    }
    let around = if most == r { (g - b) / far } else if most == g { 2. + (b - r) / far } else { 4. + (r - g) / far };
    [libm::fmod(around + 6., 6.) / 6., far / most, most, colour.alpha]
}
fn colours_tell(panel: Id) {
    let kept = picker(panel);
    let colour = to_colour(kept.now.get());
    let one = |n: f64| (n * 255. + 0.5) as u8;
    let word = format!("{:02X}{:02X}{:02X}", one(colour.red), one(colour.green), one(colour.blue));
    let word = if kept.alpha.get() { format!("{word}{:02X}", one(colour.alpha)) } else { word };
    send!(kept.word.get() as Id, "setStringValue:", text::make(&word); ());
    redraw(kept.part.get() as Id);
}
/// Somebody chose another: all who want to know hear of it.
fn colours_chosen(panel: Id, now: [f64; 4]) {
    let kept = picker(panel);
    kept.now.set(now);
    colours_tell(panel);
    let wells = kept.wells.borrow().clone();
    let none = wells.is_empty();
    for well in wells {
        send!(well as Id, "changeColor:", panel; ());
    }
    let (action, target) = (kept.action.get() as Sel, kept.target.get() as Id);
    if !action.is_null() {
        send!(app::shared(), "sendAction:to:from:", action, target, panel; bool);
    }
    if none {
        send!(app::shared(), "sendAction:to:from:", sel!("changeColor:"), null_mut::<u8>(), panel; bool);
    }
    note::say("NSColorPanelColorDidChangeNotification", panel);
}
extern "C" fn colours_colour(object: Id, _: Sel) -> Id {
    graph::new_colour(to_colour(picker(object).now.get()))
}
extern "C" fn colours_set(object: Id, _: Sel, colour: Id) {
    let kept = picker(object);
    kept.now.set(from_colour(graph::colour_of(colour), kept.now.get()));
    colours_tell(object);
}
extern "C" fn colours_mode(_: Id, _: Sel) -> i64 {
    0
}
extern "C" fn colours_alpha(object: Id, _: Sel) -> f64 {
    picker(object).now.get()[3]
}
extern "C" fn colours_shows(object: Id, _: Sel) -> bool {
    picker(object).alpha.get()
}
extern "C" fn colours_set_shows(object: Id, _: Sel, on: bool) {
    picker(object).alpha.set(on);
    colours_tell(object);
}
extern "C" fn colours_set_target(object: Id, _: Sel, target: Id) {
    picker(object).target.set(target as usize);
}
extern "C" fn colours_set_action(object: Id, _: Sel, action: Sel) {
    picker(object).action.set(action as usize);
}
extern "C" fn colours_word(object: Id, _: Sel, field: Id) {
    let word = text::shown(send!(field, "stringValue"));
    let word = word.trim().trim_start_matches('#');
    let kept = picker(object);
    match (word.len(), u32::from_str_radix(word, 16)) {
        (6, Ok(rgb)) => colours_chosen(object, from_colour(Colour { alpha: kept.now.get()[3], ..Colour::of(rgb) }, kept.now.get())),
        (8, Ok(all)) if kept.alpha.get() => colours_chosen(object, from_colour(Colour { alpha: f64::from(all & 255) / 255., ..Colour::of(all >> 8) }, kept.now.get())),
        _ => colours_tell(object),
    }
}
static HAS_WELLS: Main<bool> = Main::new(false);
pub fn well_on(well: Id, alone: bool) {
    *HAS_WELLS.get() = true;
    let panel = colours();
    let others: Vec<usize> = picker(panel).wells.borrow().iter().copied().filter(|&one| one != well as usize).collect();
    if alone {
        for other in others {
            send!(other as Id, "deactivate"; ());
        }
    }
    let mut wells = picker(panel).wells.borrow_mut();
    if !wells.contains(&(well as usize)) {
        wells.push(well as usize);
    }
    drop(wells);
    let colour = send!(well, "color");
    if !colour.is_null() {
        colours_set(panel, sel!("setColor:"), colour);
    }
    send!(panel, "makeKeyAndOrderFront:", null_mut::<u8>(); ());
}
pub fn forget_well(well: Id) {
    // The panel is not made only to be told that nobody is there.
    if *HAS_WELLS.get() {
        picker(colours()).wells.borrow_mut().retain(|&one| one != well as usize);
    }
}

/// How much of one and how light, all around, how much it covers.
const SQUARE: Rect = Rect::new(14., 14., 180., 180.);
const RING: Rect = Rect::new(208., 14., 20., 180.);
const COVER: Rect = Rect::new(240., 14., 20., 180.);
extern "C" fn field_draw(object: Id, _: Sel, _: Rect) {
    let kept = picker(panel_of(object));
    let now = kept.now.get();
    const STEP: f64 = 6.;
    let count = (SQUARE.size.width / STEP) as usize;
    let middle = |n: usize| (n as f64 + 0.5) / count as f64;
    paint(|to| {
        for y in 0..count {
            for x in 0..count {
                let one = to_colour([now[0], middle(x), 1. - middle(y), 1.]);
                to.fill_rect(Rect::new(SQUARE.at.x + x as f64 * STEP, SQUARE.at.y + y as f64 * STEP, STEP, STEP), one);
            }
            let y_at = RING.at.y + y as f64 * STEP;
            to.fill_rect(Rect::new(RING.at.x, y_at, RING.size.width, STEP), to_colour([middle(y), 1., 1., 1.]));
            if kept.alpha.get() {
                let one = to_colour([now[0], now[1], now[2], 1.]);
                to.fill_rect(Rect::new(COVER.at.x, y_at, COVER.size.width, STEP), Colour::of(look::PAPER).mixed(&one, 1. - middle(y)));
            }
        }
        let mark = |place: Rect, by: f64| {
            to.frame(place.within(-1., -1.), by + 1., 1., Colour::of(look::INK));
            to.frame(place, by, 2., Colour::of(look::PAPER));
        };
        mark(Rect::new(SQUARE.at.x + now[1] * SQUARE.size.width - 6., SQUARE.at.y + (1. - now[2]) * SQUARE.size.height - 6., 12., 12.), 6.);
        mark(Rect::new(RING.at.x - 2., RING.at.y + now[0] * RING.size.height - 4., RING.size.width + 4., 8.), 3.);
        if kept.alpha.get() {
            mark(Rect::new(COVER.at.x - 2., COVER.at.y + (1. - now[3]) * COVER.size.height - 4., COVER.size.width + 4., 8.), 3.);
        }
    });
}
extern "C" fn field_press(object: Id, _: Sel, event: Id) {
    let panel = panel_of(object);
    let kept = picker(panel);
    let at = place_of(object, event);
    let Some(which) = [SQUARE, RING, COVER].into_iter().position(|place| place.within(-3., -4.).has(at)).filter(|&n| n < 2 || kept.alpha.get()) else { return };
    let go = |event: Id| {
        let at = place_of(object, event);
        let (x, y) = (((at.x - SQUARE.at.x) / SQUARE.size.width).clamp(0., 1.), ((at.y - SQUARE.at.y) / SQUARE.size.height).clamp(0., 1.));
        let mut now = kept.now.get();
        match which {
            0 => (now[1], now[2]) = (x, 1. - y),
            // All around is where it began.
            1 => now[0] = y.min(0.9999),
            _ => now[3] = 1. - y,
        }
        if now != kept.now.get() {
            colours_chosen(panel, now);
        }
    };
    go(event);
    app::follow(|event, _| {
        if !event.is_null() {
            go(event);
        }
    });
}

// A font.

const FAMILIES: [&str; 2] = [crate::fonts::FAMILY, crate::fonts::FIXED];
static FACTORY: Main<Id> = Main::new(null_mut());
/// The program may have a class of its own for the panel.
extern "C" fn set_factory(_: Id, _: Sel, class: Id) {
    *FACTORY.get() = class;
}
static FONTS: Main<Id> = Main::new(null_mut());
fn font_panel() -> Id {
    let known = *FONTS.get();
    if !known.is_null() {
        return known;
    }
    let factory = *FACTORY.get();
    let new = if factory.is_null() { objc::new("NSFontPanel") } else { send!(send!(factory, "alloc"), "init") };
    *FONTS.get() = new;
    new
}
fn font_parts(panel: Id) -> &'static FontParts {
    kept::<FontParts>(panel)
}
extern "C" fn fonts_shared(_: Id, _: Sel) -> Id {
    font_panel()
}
extern "C" fn fonts_init(object: Id, _: Sel) -> Id {
    let object = begin(object, "Font", Size { width: 320., height: 200. }, 3);
    let (kept, inside) = (font_parts(object), content(object));
    let changed = sel!("wolfosChanged:");
    put(inside, label("Family:"), Rect::new(14., 160., 60., 20.), STILL);
    let family = make("NSPopUpButton", Rect::default());
    for one in FAMILIES {
        send!(family, "addItemWithTitle:", text::make(one); ());
    }
    send!(family, "setTarget:", object; ());
    send!(family, "setAction:", changed; ());
    kept.family.set(put(inside, family, Rect::new(80., 156., 226., 28.), STILL) as usize);
    kept.bold.set(put(inside, button_with(text::make("Bold"), object, changed, 3), Rect::new(80., 126., 80., 22.), STILL) as usize);
    kept.slanted.set(put(inside, button_with(text::make("Italic"), object, changed, 3), Rect::new(170., 126., 80., 22.), STILL) as usize);
    put(inside, label("Size:"), Rect::new(14., 95., 60., 20.), STILL);
    let size = make("NSTextField", Rect::default());
    send!(size, "setTarget:", object; ());
    send!(size, "setAction:", changed; ());
    kept.size.set(put(inside, size, Rect::new(80., 92., 70., 26.), STILL) as usize);
    let shown = label("Example Örnek 123");
    send!(shown, "setAlignment:", Side::Middle.number(); ());
    kept.shown.set(put(inside, shown, Rect::new(14., 12., 292., 70.), STILL) as usize);
    fonts_show(object, sel!("setPanelFont:isMultiple:"), things::new_font(13., false, false, false), false);
    object
}
extern "C" fn fonts_show(object: Id, _: Sel, font: Id, _: bool) {
    let kept = font_parts(object);
    let (look, size) = things::look_of(font);
    send!(kept.family.get() as Id, "selectItemAtIndex:", i64::from(look.fixed); ());
    send!(kept.bold.get() as Id, "setState:", i64::from(look.bold); ());
    send!(kept.slanted.get() as Id, "setState:", i64::from(look.slanted); ());
    send!(kept.size.get() as Id, "setObjectValue:", number::real(size); ());
    send!(kept.shown.get() as Id, "setFont:", things::new_font(size.min(40.), look.bold, look.slanted, look.fixed); ());
}
/// What the panel says a font shall be.
fn font_now(panel: Id) -> Id {
    let kept = font_parts(panel);
    let on = |button: &Cell<usize>| send!(button.get() as Id, "state"; i64) == 1;
    let size = send!(send!(kept.size.get() as Id, "stringValue"), "doubleValue"; f64);
    let size = if size > 0. { size.clamp(1., 500.) } else { 13. };
    things::new_font(size, on(&kept.bold), on(&kept.slanted), send!(kept.family.get() as Id, "indexOfSelectedItem"; i64) == 1)
}
extern "C" fn fonts_convert(object: Id, _: Sel, _: Id) -> Id {
    font_now(object)
}
extern "C" fn fonts_changed(object: Id, name: Sel, _: Id) {
    let font = font_now(object);
    fonts_show(object, name, font, false);
    let manager = manager(null_mut(), name);
    kept::<Fonts>(manager).chosen.set(font);
    manager_send(manager, name);
}

fn fonts_kept(object: Id) -> &'static Fonts {
    kept::<Fonts>(object)
}
extern "C" fn manager(_: Id, _: Sel) -> Id {
    one_for_all!("NSFontManager")
}
extern "C" fn manager_target(object: Id, _: Sel) -> Id {
    fonts_kept(object).target.get() as Id
}
extern "C" fn manager_set_target(object: Id, _: Sel, target: Id) {
    fonts_kept(object).target.set(target as usize);
}
extern "C" fn manager_action(object: Id, _: Sel) -> Sel {
    let own = fonts_kept(object).action.get() as Sel;
    if own.is_null() { sel!("changeFont:") } else { own }
}
extern "C" fn manager_set_action(object: Id, _: Sel, action: Sel) {
    fonts_kept(object).action.set(action as usize);
}
extern "C" fn manager_send(object: Id, name: Sel) -> bool {
    send!(app::shared(), "sendAction:to:from:", manager_action(object, name), manager_target(object, name), object; bool)
}
extern "C" fn manager_font(object: Id, _: Sel) -> Id {
    fonts_kept(object).chosen.get()
}
extern "C" fn manager_set_font(object: Id, _: Sel, font: Id, several: bool) {
    fonts_kept(object).chosen.set(font);
    if !font.is_null() {
        send!(font_panel(), "setPanelFont:isMultiple:", font, several; ());
    }
}
extern "C" fn manager_panel(_: Id, _: Sel, _: bool) -> Id {
    font_panel()
}
extern "C" fn manager_open(_: Id, _: Sel, _: Id) {
    send!(font_panel(), "makeKeyAndOrderFront:", null_mut::<u8>(); ());
}
extern "C" fn manager_convert(_: Id, _: Sel, font: Id) -> Id {
    send!(font_panel(), "panelConvertFont:", font)
}
fn other_font(font: Id, change: impl FnOnce(&mut crate::fonts::Look, &mut f64)) -> Id {
    let (mut look, mut size) = things::look_of(font);
    change(&mut look, &mut size);
    things::new_font(size, look.bold, look.slanted, look.fixed)
}
extern "C" fn manager_size(_: Id, _: Sel, font: Id, size: f64) -> Id {
    other_font(font, |_, now| *now = size)
}
extern "C" fn manager_family(_: Id, _: Sel, font: Id, family: Id) -> Id {
    let family = text::shown(family);
    match FAMILIES.iter().position(|one| *one == family) {
        Some(n) => other_font(font, |look, _| look.fixed = n == 1),
        None => font,
    }
}
fn with_traits(font: Id, traits: usize, on: bool) -> Id {
    other_font(font, |look, _| {
        if traits & 1 != 0 {
            look.slanted = on;
        }
        if traits & 2 != 0 {
            look.bold = on;
        }
        if traits & 0x400 != 0 {
            look.fixed = on;
        }
        // Not bold, and not slanted, have bits of their own.
        if on && traits & 4 != 0 {
            look.bold = false;
        }
        if on && traits & 0x100_0000 != 0 {
            look.slanted = false;
        }
    })
}
extern "C" fn manager_have(_: Id, _: Sel, font: Id, traits: usize) -> Id {
    with_traits(font, traits, true)
}
extern "C" fn manager_have_not(_: Id, _: Sel, font: Id, traits: usize) -> Id {
    with_traits(font, traits, false)
}
extern "C" fn manager_traits(_: Id, _: Sel, font: Id) -> usize {
    let (look, _) = things::look_of(font);
    usize::from(look.slanted) | if look.bold { 2 } else { 0 } | if look.fixed { 0x400 } else { 0 }
}
extern "C" fn manager_weight(_: Id, _: Sel, font: Id) -> i64 {
    if things::look_of(font).0.bold { 9 } else { 5 }
}
extern "C" fn manager_families(_: Id, _: Sel) -> Id {
    list::make(&FAMILIES.map(text::make))
}
/// All fonts of a family: plain, bold, slanted and both.
fn members(fixed: bool) -> [Id; 4] {
    [(false, false), (true, false), (false, true), (true, true)].map(|(bold, slanted)| things::new_font(13., bold, slanted, fixed))
}
extern "C" fn manager_fonts(_: Id, _: Sel) -> Id {
    let all: Vec<Id> = [false, true].into_iter().flat_map(members).map(|font| send!(font, "fontName")).collect();
    list::make(&all)
}
extern "C" fn manager_members(object: Id, name: Sel, family: Id) -> Id {
    let family = text::shown(family);
    let Some(n) = FAMILIES.iter().position(|one| *one == family) else { return null_mut() };
    let all = members(n == 1).map(|font| {
        list::make(&[send!(font, "fontName"), text::make(&things::font_words(font).1), number::whole(manager_weight(object, name, font)), number::whole(manager_traits(object, name, font) as i64)])
    });
    list::make(&all)
}
extern "C" fn manager_find(object: Id, name: Sel, family: Id, traits: usize, weight: i64, size: f64) -> Id {
    let font = manager_family(object, name, things::new_font(size, weight > 6, false, false), family);
    let known = FAMILIES.contains(&&*text::shown(family));
    if known { with_traits(font, traits & !4, true) } else { null_mut() }
}
extern "C" fn manager_same(_: Id, _: Sel, family: Id, _: Id) -> Id {
    family
}
