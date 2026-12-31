//! Panels: `NSAlert`, `NSOpenPanel` and `NSSavePanel`, the panels for colours and
//! fonts with `NSFontManager`, and what is told about a program.

use alloc::{boxed::Box, format, string::String, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use wolfos_cocoa::{
    paint::Colour,
    shape::{Point, Rect, Size},
};

use super::{
    Known, app,
    colour::{self, look},
    control, field, view, window,
};
use crate::{
    block,
    draw::letters,
    found::{self, Held, files, list, note, text},
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
    sys::sys,
};

#[derive(Default)]
struct Alert {
    title: Held,
    info: Held,
    kind: Cell<usize>,
    buttons: RefCell<Vec<Held>>,
    window: Held,
    more: Held,
    /// "Do not ask again."
    never: Held,
    delegate: Known,
    helps: Cell<bool>,
}
keeps!(Alert);
#[derive(Default)]
struct Files {
    opens: Cell<bool>,
    folder: RefCell<String>,
    all: RefCell<Vec<(String, bool)>>,
    kinds: Held,
    name: Held,
    table: Held,
    place: Held,
    says: Held,
    files: Cell<Option<bool>>,
    folders: Cell<bool>,
    many: Cell<bool>,
    hidden: Cell<bool>,
    others: Cell<bool>,
    prompt: Held,
    message: Held,
    button: Held,
    more: Held,
    chosen: RefCell<Vec<String>>,
    built: Cell<bool>,
    delegate: Known,
}
keeps!(Files);
#[derive(Default)]
struct Colours {
    colour: Held,
    bars: RefCell<Vec<Held>>,
    code: Held,
    alpha: Cell<bool>,
    always: Cell<bool>,
    target: Known,
    action: Cell<usize>,
    wells: RefCell<Vec<usize>>,
}
keeps!(Colours);
#[derive(Default)]
struct Fonts {
    font: Held,
    families: Held,
    styles: Held,
    size: Held,
    sample: Held,
    enabled: Cell<Option<bool>>,
    more: Held,
}
keeps!(Fonts);
#[derive(Default)]
struct Manager {
    font: Held,
    many: Cell<bool>,
    target: Known,
    action: Cell<usize>,
    /// What the next `convertFont:` does.
    how: Cell<Change>,
    enabled: Cell<Option<bool>>,
}
keeps!(Manager);
#[derive(Clone, Copy, Default)]
enum Change {
    #[default]
    Panel,
    Larger,
    Smaller,
    With(usize),
    Without(usize),
}

pub const CLASSES: &[Own] = &[
    Own { name: "NSAlert", parent: "NSObject", keeps: keeping::<Alert>(), does: does! {
        "messageText" title; "setMessageText:" set_title; "informativeText" info; "setInformativeText:" set_info; "alertStyle" kind; "setAlertStyle:" set_kind; "addButtonWithTitle:" add; "buttons" buttons; "window" its_window;
        "runModal" run; "beginSheetModalForWindow:completionHandler:" begin; "beginSheetModalForWindow:modalDelegate:didEndSelector:contextInfo:" begin_so; "accessoryView" more; "setAccessoryView:" set_more;
        "icon" found::none; "setIcon:" view::say_no; "showsHelp" helps; "setShowsHelp:" set_helps; "showsSuppressionButton" may_never; "setShowsSuppressionButton:" set_may_never; "suppressionButton" never;
        "delegate" delegate; "setDelegate:" set_delegate; "layout" lay; "wolfPressed:" pressed; "helpAnchor" found::none; "setHelpAnchor:" view::say_no;
    }, class_does: does! { "alertWithError:" of_error; } },
    Own { name: "NSSavePanel", parent: "NSPanel", keeps: keeping::<Files>(), does: does! {
        "runModal" files_run; "beginSheetModalForWindow:completionHandler:" files_begin; "beginWithCompletionHandler:" files_begin_alone; "runModalForDirectory:file:" files_run_at; "URL" files_url; "filename" files_name; "directoryURL" files_folder;
        "setDirectoryURL:" files_set_folder; "directory" files_folder_path; "setDirectory:" files_set_folder_path; "nameFieldStringValue" files_typed; "setNameFieldStringValue:" files_set_typed; "allowedFileTypes" files_kinds;
        "setAllowedFileTypes:" files_set_kinds; "setAllowedContentTypes:" view::say_no; "allowsOtherFileTypes" files_others; "setAllowsOtherFileTypes:" files_set_others; "canCreateDirectories" view::yes; "setCanCreateDirectories:" ignored;
        "showsHiddenFiles" files_hidden; "setShowsHiddenFiles:" files_set_hidden; "setCanSelectHiddenExtension:" ignored; "setExtensionHidden:" ignored; "isExtensionHidden" view::no; "treatsFilePackagesAsDirectories" view::yes;
        "setTreatsFilePackagesAsDirectories:" ignored; "prompt" files_prompt; "setPrompt:" files_set_prompt; "message" files_message; "setMessage:" files_set_message; "setNameFieldLabel:" view::say_no; "accessoryView" files_more;
        "setAccessoryView:" files_set_more; "delegate" files_delegate; "setDelegate:" files_set_delegate; "validateVisibleColumns" block::nothing; "wolfOk:" files_ok; "wolfCancel:" files_cancel; "ok:" files_ok; "cancel:" files_cancel; "wolfUp:" files_up;
        "wolfGo:" files_go; "wolfNew:" files_new; "numberOfRowsInTableView:" files_count; "tableView:objectValueForTableColumn:row:" files_at; "tableViewSelectionDidChange:" files_chose; "setTitleVisible:" ignored; "setShowsTagField:" ignored;
    }, class_does: does! { "savePanel" new_save; } },
    Own { name: "NSOpenPanel", parent: "NSSavePanel", keeps: None, does: does! {
        "URLs" files_urls; "filenames" files_names; "canChooseFiles" files_may; "setCanChooseFiles:" files_set_may; "canChooseDirectories" folders_may; "setCanChooseDirectories:" folders_set_may; "allowsMultipleSelection" files_many;
        "setAllowsMultipleSelection:" files_set_many; "resolvesAliases" view::yes; "setResolvesAliases:" ignored;
    }, class_does: does! { "openPanel" new_open; } },
    Own { name: "NSColorPanel", parent: "NSPanel", keeps: keeping::<Colours>(), does: does! {
        "color" ink; "setColor:" set_ink; "showsAlpha" with_alpha; "setShowsAlpha:" set_with_alpha; "alpha" alpha; "isContinuous" always; "setContinuous:" set_always; "setTarget:" set_target; "setAction:" set_action; "setMode:" set_count;
        "mode" zero; "wolfSlid:" slid; "wolfCode:" coded; "close" colours_close; "orderOut:" colours_away; "accessoryView" found::none; "setAccessoryView:" view::say_no; "attachColorList:" view::say_no;
    }, class_does: does! { "sharedColorPanel" shared_colours; "sharedColorPanelExists" view::yes; "setPickerMask:" set_count; "setPickerMode:" set_count; } },
    Own { name: "NSFontPanel", parent: "NSPanel", keeps: keeping::<Fonts>(), does: does! {
        "setPanelFont:isMultiple:" set_panel_font; "panelConvertFont:" panel_convert; "isEnabled" fonts_enabled; "setEnabled:" fonts_set_enabled; "reloadDefaultFontFamilies" block::nothing; "wolfFont:" font_chosen; "worksWhenModal" view::yes;
        "accessoryView" fonts_more; "setAccessoryView:" fonts_set_more;
    }, class_does: does! { "sharedFontPanel" shared_fonts; "sharedFontPanelExists" view::yes; } },
    Own { name: "NSFontManager", parent: "NSObject", keeps: keeping::<Manager>(), does: does! {
        "selectedFont" manager_font; "setSelectedFont:isMultiple:" manager_set_font; "isMultiple" manager_many; "convertFont:" convert; "fontPanel:" manager_panel; "orderFrontFontPanel:" manager_front; "target" manager_target;
        "setTarget:" manager_set_target; "action" manager_action; "setAction:" manager_set_action; "sendAction" manager_act; "addFontTrait:" manager_with; "removeFontTrait:" manager_without; "modifyFont:" manager_change;
        "availableFontFamilies" all_families; "availableFonts" all_families; "availableFontNamesWithTraits:" names_with; "availableMembersOfFontFamily:" members; "traitsOfFont:" traits; "weightOfFont:" weight; "fontWithFamily:traits:weight:size:" font_with;
        "convertFont:toSize:" to_size; "convertFont:toHaveTrait:" to_have; "convertFont:toNotHaveTrait:" to_lose; "convertFont:toFamily:" to_family; "convertFont:toFace:" to_family; "convertWeight:ofFont:" to_weight; "setEnabled:" manager_set_enabled;
        "isEnabled" manager_enabled; "setDelegate:" view::say_no; "delegate" found::none; "localizedNameForFamily:face:" local_name; "setSelectedAttributes:isMultiple:" manager_looks;
    }, class_does: does! { "sharedFontManager" shared_manager; "setFontPanelFactory:" set_panel_kind; "setFontManagerFactory:" set_manager_kind; } },
];

extern "C" fn ignored(_: Id, _: Sel, _: bool) {}
extern "C" fn zero(_: Id, _: Sel) -> usize {
    0
}
extern "C" fn set_count(_: Id, _: Sel, _: usize) {}

// How panels are made.

/// A window of a kind, which who asks has.
fn new_window(class: Id, size: Size, title: &str) -> Id {
    let new = send!(send!(class, "alloc"), "initWithContentRect:styleMask:backing:defer:", Rect { at: Point { x: 200., y: 200. }, size }, 3usize, 2usize, true);
    send!(new, "setReleasedWhenClosed:", false; ());
    send!(new, "setTitle:", text::make(title); ());
    new
}
fn into(window: Id, one: Id, r: Rect) -> Id {
    view::set_frame(one, core::ptr::null(), r);
    send!(send!(window, "contentView"), "addSubview:", one; ());
    one
}
fn button(title: &str, to: Id, what: Sel) -> Id {
    send!(objc::class("NSButton").cast(), "buttonWithTitle:target:action:", text::make(title), to, what)
}
fn wide_of(button: Id) -> f64 {
    view::own_size(button).width.max(76.)
}

// Alerts.

fn alert(object: Id) -> &'static Alert {
    kept::<Alert>(object)
}
macro_rules! of_alert {
    ($($get:ident $set:ident $field:ident $how:ident $kind:ty;)*) => {$(
        extern "C" fn $get(object: Id, _: Sel) -> $kind {
            alert(object).$field.get()
        }
        extern "C" fn $set(object: Id, _: Sel, value: $kind) {
            alert(object).$field.$how(value);
        }
    )*};
}
of_alert! {
    title set_title title set_copy Id;
    info set_info info set_copy Id;
    kind set_kind kind set usize;
    more set_more more set Id;
    delegate set_delegate delegate set Id;
    helps set_helps helps set bool;
}
extern "C" fn of_error(_: Id, _: Sel, error: Id) -> Id {
    let new = objc::autorelease(objc::new("NSAlert"));
    if !error.is_null() {
        alert(new).title.set(send!(error, "localizedDescription"));
        alert(new).info.set(send!(error, "localizedRecoverySuggestion"));
        let options = send!(error, "localizedRecoveryOptions");
        for one in if options.is_null() { Vec::new() } else { list::items(options) } {
            add(new, core::ptr::null(), one);
        }
    }
    new
}
extern "C" fn add(object: Id, _: Sel, title: Id) -> Id {
    let new = button(&text::shown(title), object, sel!("wolfPressed:"));
    let mut all = alert(object).buttons.borrow_mut();
    send!(new, "setTag:", 1000 + all.len() as isize; ());
    // The first is what Enter means, and one that is called so what Escape does.
    if all.is_empty() {
        send!(new, "setKeyEquivalent:", text::make("\r"); ());
    } else if matches!(text::shown(title).as_str(), "Cancel" | "No") {
        send!(new, "setKeyEquivalent:", text::make("\u{1b}"); ());
    }
    all.push(Held::with(new));
    new
}
extern "C" fn buttons(object: Id, _: Sel) -> Id {
    let all: Vec<Id> = alert(object).buttons.borrow().iter().map(Held::get).collect();
    list::make(&all)
}
extern "C" fn never(object: Id, _: Sel) -> Id {
    let it = alert(object);
    if it.never.get().is_null() {
        it.never.set(send!(objc::class("NSButton").cast(), "checkboxWithTitle:target:action:", text::make("Do not show this message again"), null_mut::<u8>(), core::ptr::null::<u8>()));
        send!(it.never.get(), "setHidden:", true; ());
    }
    it.never.get()
}
extern "C" fn may_never(object: Id, _: Sel) -> bool {
    let own = alert(object).never.get();
    !own.is_null() && !view::view(own).hidden.get()
}
extern "C" fn set_may_never(object: Id, name: Sel, is: bool) {
    send!(never(object, name), "setHidden:", !is; ());
}
extern "C" fn its_window(object: Id, _: Sel) -> Id {
    let it = alert(object);
    if it.window.get().is_null() {
        let new = new_window(objc::class("NSPanel").cast(), Size { width: 420., height: 120. }, "");
        send!(new, "setTitle:", text::make(&app::title()); ());
        it.window.set(new);
        objc::release(new);
    }
    it.window.get()
}
/// A sign for what kind of a message it is.
fn sign(kind: usize) -> Id {
    let image = objc::autorelease(send!(send!(objc::class("NSImage").cast(), "alloc"), "initWithSize:", Size { width: 48., height: 48. }));
    send!(image, "lockFocus"; ());
    let ink = colour::ink(match kind {
        0 => 0xf2a33a,
        2 => 0xd9483b,
        _ => look::ACCENT,
    });
    if kind == 1 {
        colour::fill(&colour::oval(Rect::new(4., 4., 40., 40.)), ink);
        colour::fill(&colour::round(Rect::new(22., 13., 4., 14.), 2.), colour::ink(0xffffff));
        colour::fill(&colour::oval(Rect::new(21.5, 30., 5., 5.)), colour::ink(0xffffff));
    } else {
        colour::fill(&colour::lines(&[(24., 45.), (3., 6.), (45., 6.), (24., 45.)]), ink);
        colour::fill(&colour::round(Rect::new(22., 18., 4., 15.), 2.), colour::ink(0xffffff));
        colour::fill(&colour::oval(Rect::new(21.5, 10., 5., 5.)), colour::ink(0xffffff));
    }
    send!(image, "unlockFocus"; ());
    image
}
/// Put it together, from below.
extern "C" fn lay(object: Id, name: Sel) {
    let it = alert(object);
    if it.buttons.borrow().is_empty() {
        add(object, name, text::make("OK"));
    }
    let window = its_window(object, name);
    for old in view::children_of(send!(window, "contentView")) {
        send!(old, "removeFromSuperview"; ());
    }
    let (left, wide) = (88., 312.);
    let mut texts = Vec::new();
    for (what, bold) in [(it.title.get(), true), (it.info.get(), false)] {
        if text::units(what).is_empty() {
            continue;
        }
        let one = field::wrapped(what);
        send!(one, "setFont:", control::font(if bold { 13. } else { 12. }, bold); ());
        send!(one, "setSelectable:", !bold; ());
        send!(one, "setPreferredMaxLayoutWidth:", wide; ());
        texts.push((one, view::own_size(one).height));
    }
    let (more, own) = (it.more.get(), it.never.get());
    let more_high = if more.is_null() { 0. } else { view::size(more).height + 12. };
    let never_high = if may_never(object, name) { 26. } else { 0. };
    let words: f64 = texts.iter().map(|one| one.1 + 8.).sum();
    let high = 20. + 26. + 16. + never_high + more_high + words.max(56.) + 12.;
    send!(window, "setContentSize:", Size { width: 420., height: high }; ());
    // Buttons from the right, the first there.
    let mut x = 404.;
    for one in it.buttons.borrow().iter() {
        let wide = wide_of(one.get());
        x -= wide;
        into(window, one.get(), Rect::new(x, 18., wide, 26.));
        x -= 8.;
    }
    let mut y = 60.;
    if never_high > 0. {
        into(window, own, Rect::new(left, y, wide, 20.));
        y += never_high;
    }
    if !more.is_null() {
        let size = view::size(more);
        into(window, more, Rect::new(left, y, size.width, size.height));
    }
    let mut top = high - 18.;
    for (one, tall) in texts {
        into(window, one, Rect::new(left, top - tall, wide, tall));
        top -= tall + 8.;
    }
    let image = objc::autorelease(objc::new("NSImageView"));
    send!(image, "setImage:", sign(it.kind.get()); ());
    into(window, image, Rect::new(24., high - 66., 48., 48.));
}
extern "C" fn pressed(object: Id, name: Sel, from: Id) {
    let window = its_window(object, name);
    let answer = send!(from, "tag"; isize);
    if send!(window, "isSheet"; bool) {
        window::end_sheet(window, answer);
    } else {
        app::stop_modal_with(app::app(), name, answer);
    }
}
extern "C" fn run(object: Id, name: Sel) -> isize {
    objc::retain(object);
    lay(object, name);
    let window = its_window(object, name);
    let answer = app::modal(window);
    send!(window, "orderOut:", null_mut::<u8>(); ());
    objc::autorelease(object);
    answer
}
extern "C" fn begin(object: Id, name: Sel, parent: Id, then: Id) {
    lay(object, name);
    // It is there as long as its sheet.
    objc::set_bound(its_window(object, name), pressed as *const () as usize, object, 1);
    window::begin_sheet(parent, its_window(object, name), window::Then::Block(then as usize));
}
text::with_words! { run_plain run_plain_words 5 "r9"; }
/// Which of three it was: 1, 0, or -1 for the last.
extern "C" fn run_plain_words(title: Id, form: Id, first: Id, second: Id, third: Id, words: *mut crate::stdio::Rest) -> isize {
    let new = objc::autorelease(objc::new("NSAlert"));
    alert(new).title.set(if title.is_null() { text::make("Alert") } else { title });
    if !form.is_null() {
        alert(new).info.set(text::format(form, words));
    }
    add(new, core::ptr::null(), if first.is_null() { text::make("OK") } else { first });
    for one in [second, third] {
        if !one.is_null() {
            add(new, core::ptr::null(), one);
        }
    }
    match run(new, core::ptr::null()) {
        1000 => 1,
        1001 if !second.is_null() => 0,
        1001 | 1002 => -1,
        other => other,
    }
}
/// Ask on a window, or alone if there is none that can be asked on; `then` is told which
/// button it was: the first is 1000.
pub fn ask(parent: Id, title: &str, info: &str, buttons: &[&str], then: impl FnOnce(isize) + 'static) {
    let new = objc::autorelease(objc::new("NSAlert"));
    alert(new).info.set(text::make(info));
    ask_by(new, parent, title, buttons, then);
}
/// The same with a view of one's own under the words.
pub fn ask_for(parent: Id, title: &str, more: Id, buttons: &[&str], then: impl FnOnce(isize) + 'static) {
    let new = objc::autorelease(objc::new("NSAlert"));
    send!(new, "setAccessoryView:", more; ());
    ask_by(new, parent, title, buttons, then);
}
fn ask_by(new: Id, parent: Id, title: &str, buttons: &[&str], then: impl FnOnce(isize) + 'static) {
    alert(new).title.set(text::make(title));
    for one in buttons {
        add(new, core::ptr::null(), text::make(one));
    }
    if !can_have(parent) {
        return then(run(new, core::ptr::null()));
    }
    lay(new, core::ptr::null());
    let window = its_window(new, core::ptr::null());
    objc::set_bound(window, pressed as *const () as usize, new, 1);
    window::begin_sheet(parent, window, window::Then::Own(Box::new(then)));
}
fn can_have(parent: Id) -> bool {
    !parent.is_null() && window::is_shown(parent) && send!(parent, "attachedSheet").is_null()
}
/// The same for a panel that chooses files.
pub fn choose(parent: Id, panel: Id, then: impl FnOnce(isize) + 'static) {
    if !can_have(parent) {
        return then(send!(panel, "runModal"; isize));
    }
    files_build(panel);
    window::begin_sheet(parent, panel, window::Then::Own(Box::new(then)));
}
extern "C" fn begin_so(object: Id, name: Sel, parent: Id, who: Id, what: Sel, with: usize) {
    lay(object, name);
    let window = its_window(object, name);
    // Who is told gets the alert, not its window.
    window::begin_sheet(parent, window, window::Then::Alert(object as usize, who as usize, what as usize, with));
}

/// What is told about the program.
pub fn about() {
    let new = objc::autorelease(objc::new("NSAlert"));
    alert(new).title.set(text::make(&app::title()));
    alert(new).info.set(text::make("A macOS program, run by WolfDarwin."));
    alert(new).kind.set(1);
    run(new, core::ptr::null());
}

// Files.

fn files_of(object: Id) -> &'static Files {
    kept::<Files>(object)
}
fn new_files(class: Id, opens: bool) -> Id {
    let new = objc::autorelease(new_window(class, Size { width: 560., height: 400. }, if opens { "Open" } else { "Save" }));
    let it = files_of(new);
    it.opens.set(opens);
    *it.folder.borrow_mut() = {
        let home = text::home();
        if files::kind(&home) == Some(true) { home } else { String::from("/") }
    };
    new
}
extern "C" fn new_save(class: Id, _: Sel) -> Id {
    new_files(class, false)
}
extern "C" fn new_open(class: Id, _: Sel) -> Id {
    new_files(class, true)
}
fn files_build(object: Id) {
    let it = files_of(object);
    let place = field::label("");
    if !it.built.replace(true) {
        let name = core::ptr::null();
        it.place.set(into(object, place, Rect::new(84., 363., 370., 20.)));
        into(object, button("Up", object, sel!("wolfUp:")), Rect::new(16., 361., 60., 25.));
        let own_new = button("New Folder", object, sel!("wolfNew:"));
        if !it.opens.get() {
            into(object, own_new, Rect::new(450., 361., 94., 25.));
        }
        let table = objc::autorelease(objc::new("NSTableView"));
        let column = objc::autorelease(send!(send!(objc::class("NSTableColumn").cast(), "alloc"), "initWithIdentifier:", text::make("name")));
        send!(column, "setWidth:", 480.0f64; ());
        send!(column, "setEditable:", false; ());
        send!(table, "addTableColumn:", column; ());
        send!(table, "setHeaderView:", null_mut::<u8>(); ());
        send!(table, "setUsesAlternatingRowBackgroundColors:", true; ());
        send!(table, "setAllowsMultipleSelection:", it.many.get(); ());
        send!(table, "setDataSource:", object; ());
        send!(table, "setDelegate:", object; ());
        send!(table, "setTarget:", object; ());
        send!(table, "setDoubleAction:", sel!("wolfGo:"); ());
        it.table.set(table);
        let low = if it.opens.get() { 56. } else { 92. };
        let scroll = objc::autorelease(objc::new("NSScrollView"));
        send!(scroll, "setBorderType:", 1usize; ());
        send!(scroll, "setHasVerticalScroller:", true; ());
        send!(scroll, "setAutohidesScrollers:", true; ());
        into(object, scroll, Rect::new(16., low, 528., 352. - low));
        send!(scroll, "setDocumentView:", table; ());
        if !it.opens.get() {
            into(object, field::label("Name:"), Rect::new(16., 58., 48., 20.));
            if it.name.get().is_null() {
                files_set_typed(object, name, text::make("Untitled"));
            }
            into(object, it.name.get(), Rect::new(68., 56., 476., 24.));
            send!(object, "setInitialFirstResponder:", it.name.get(); ());
        } else {
            send!(object, "setInitialFirstResponder:", table; ());
        }
        let prompt = text::shown(it.prompt.get());
        let ok = button(if !prompt.is_empty() { &prompt } else if it.opens.get() { "Open" } else { "Save" }, object, sel!("wolfOk:"));
        send!(ok, "setKeyEquivalent:", text::make("\r"); ());
        let cancel = button("Cancel", object, sel!("wolfCancel:"));
        send!(cancel, "setKeyEquivalent:", text::make("\u{1b}"); ());
        let wide = wide_of(ok);
        it.button.set(into(object, ok, Rect::new(544. - wide, 16., wide, 26.)));
        into(object, cancel, Rect::new(544. - wide - 8. - 76., 16., 76., 26.));
        let says = field::label(&text::shown(it.message.get()));
        it.says.set(into(object, says, Rect::new(16., 18., 360., 20.)));
        if !it.more.get().is_null() {
            let size = view::size(it.more.get());
            into(object, it.more.get(), Rect::new(16., 18., size.width.min(360.), size.height.min(32.)));
        }
    }
    files_read(object);
}
/// Whether a file is of a kind that is wanted.
fn is_wanted(object: Id, name: &str) -> bool {
    let kinds = files_of(object).kinds.get();
    if kinds.is_null() {
        return true;
    }
    let end = name.rsplit_once('.').map_or("", |two| two.1).to_lowercase();
    list::items(kinds).into_iter().any(|kind| text::shown(kind).to_lowercase() == end)
}
fn files_read(object: Id) {
    let it = files_of(object);
    let folder = it.folder.borrow().clone();
    let base = folder.trim_end_matches('/');
    let mut all: Vec<(String, bool)> = files::names(&folder).unwrap_or_default().into_iter().filter(|name| it.hidden.get() || !files::is_hidden(&format!("{base}/{name}"))).map(|name| {
        let is = files::kind(&format!("{base}/{name}")) == Some(true);
        (name, is)
    }).filter(|one| one.1 || it.files.get().unwrap_or(true) && (!it.opens.get() || is_wanted(object, &one.0))).collect();
    all.sort_by_key(|one| !one.1);
    *it.all.borrow_mut() = all;
    send!(it.place.get(), "setStringValue:", text::make(&folder); ());
    send!(it.table.get(), "deselectAll:", null_mut::<u8>(); ());
    send!(it.table.get(), "reloadData"; ());
    files_check(object);
}
/// Whether there is something to open.
fn files_check(object: Id) {
    let it = files_of(object);
    if it.button.get().is_null() || !it.opens.get() {
        return;
    }
    let chosen = files_rows(object);
    let may = |one: &(String, bool)| if one.1 { it.folders.get() } else { it.files.get().unwrap_or(true) };
    // A folder that can't be chosen is gone into.
    let good = if chosen.is_empty() { it.folders.get() } else { chosen.len() == 1 && chosen[0].1 || chosen.iter().all(may) };
    send!(it.button.get(), "setEnabled:", good; ());
}
fn files_rows(object: Id) -> Vec<(String, bool)> {
    let it = files_of(object);
    let all = it.all.borrow();
    list::places_of(send!(it.table.get(), "selectedRowIndexes")).iter().filter_map(|n| all.get(n).cloned()).collect()
}
extern "C" fn files_count(object: Id, _: Sel, _: Id) -> isize {
    files_of(object).all.borrow().len() as isize
}
extern "C" fn files_at(object: Id, _: Sel, _: Id, _: Id, row: isize) -> Id {
    let all = files_of(object).all.borrow();
    all.get(row as usize).map_or(null_mut(), |one| text::make(&if one.1 { format!("{}/", one.0) } else { one.0.clone() }))
}
extern "C" fn files_chose(object: Id, name: Sel, _: Id) {
    let it = files_of(object);
    files_check(object);
    if let Some(one) = files_rows(object).first().filter(|one| !one.1 && !it.opens.get()) {
        files_set_typed(object, name, text::make(&one.0));
    }
}
fn enter(object: Id, name: &str) {
    let it = files_of(object);
    let next = format!("{}/{name}", it.folder.borrow().trim_end_matches('/'));
    *it.folder.borrow_mut() = next;
    files_read(object);
}
extern "C" fn files_up(object: Id, _: Sel, _: Id) {
    let it = files_of(object);
    let up = it.folder.borrow().trim_end_matches('/').rsplit_once('/').map_or(String::from("/"), |two| if two.0.is_empty() { String::from("/") } else { two.0.into() });
    *it.folder.borrow_mut() = up;
    files_read(object);
}
extern "C" fn files_new(object: Id, _: Sel, _: Id) {
    let base = String::from(files_of(object).folder.borrow().trim_end_matches('/'));
    let name = (1..100).map(|n| if n == 1 { String::from("New Folder") } else { format!("New Folder {n}") }).find(|name| files::kind(&format!("{base}/{name}")).is_none());
    if let Some(name) = name {
        let path = [base.as_bytes(), b"/", name.as_bytes(), b"\0"].concat();
        if sys!(83, path.as_ptr(), 0o777).is_ok() {
            enter(object, &name);
        }
    }
}
/// Two clicks: into a folder, or that is the file.
extern "C" fn files_go(object: Id, name: Sel, from: Id) {
    match files_rows(object).first() {
        Some(one) if one.1 => enter(object, &one.0),
        Some(_) => files_ok(object, name, from),
        None => {}
    }
}
extern "C" fn files_ok(object: Id, _: Sel, _: Id) {
    let it = files_of(object);
    let base = String::from(it.folder.borrow().trim_end_matches('/'));
    let chosen = files_rows(object);
    let all: Vec<String> = if it.opens.get() {
        if chosen.len() == 1 && chosen[0].1 && !it.folders.get() {
            return enter(object, &chosen[0].0);
        }
        if chosen.is_empty() {
            if !it.folders.get() {
                return;
            }
            alloc::vec![it.folder.borrow().clone()]
        } else {
            chosen.iter().map(|one| format!("{base}/{}", one.0)).collect()
        }
    } else {
        let mut name = text::shown(files_typed(object, core::ptr::null()));
        if name.is_empty() {
            return;
        }
        // It gets the ending it is to have.
        if !it.kinds.get().is_null() && !it.others.get() && !is_wanted(object, &name) {
            if let Some(&first) = list::items(it.kinds.get()).first() {
                name = format!("{name}.{}", text::shown(first));
            }
        }
        let path = if name.starts_with('/') { name.clone() } else { format!("{base}/{name}") };
        match files::kind(&path) {
            Some(true) => {
                files_set_typed(object, core::ptr::null(), text::make(""));
                *it.folder.borrow_mut() = path;
                return files_read(object);
            }
            Some(false) => {
                let ask = objc::autorelease(objc::new("NSAlert"));
                alert(ask).title.set(text::make(&format!("“{name}” already exists. Do you want to replace it?")));
                add(ask, core::ptr::null(), text::make("Cancel"));
                add(ask, core::ptr::null(), text::make("Replace"));
                if run(ask, core::ptr::null()) != 1001 {
                    return;
                }
            }
            None => {}
        }
        alloc::vec![path]
    };
    *it.chosen.borrow_mut() = all;
    files_end(object, 1);
}
extern "C" fn files_cancel(object: Id, _: Sel, _: Id) {
    files_of(object).chosen.borrow_mut().clear();
    files_end(object, 0);
}
fn files_end(object: Id, answer: isize) {
    if send!(object, "isSheet"; bool) {
        window::end_sheet(object, answer);
    } else {
        app::stop_modal_with(app::app(), core::ptr::null(), answer);
    }
}
extern "C" fn files_run(object: Id, _: Sel) -> isize {
    objc::retain(object);
    files_build(object);
    let answer = app::modal(object);
    send!(object, "orderOut:", null_mut::<u8>(); ());
    objc::autorelease(object);
    // One whose window was closed chose nothing.
    answer.max(0)
}
extern "C" fn files_run_at(object: Id, name: Sel, folder: Id, file: Id) -> isize {
    if !folder.is_null() {
        files_set_folder_path(object, name, folder);
    }
    if !file.is_null() {
        files_set_typed(object, name, file);
    }
    files_run(object, name)
}
extern "C" fn files_begin(object: Id, _: Sel, parent: Id, then: Id) {
    files_build(object);
    window::begin_sheet(parent, object, window::Then::Block(then as usize));
}
extern "C" fn files_begin_alone(object: Id, name: Sel, then: Id) {
    files_begin(object, name, null_mut(), then);
}
extern "C" fn files_url(object: Id, _: Sel) -> Id {
    files_of(object).chosen.borrow().first().map_or(null_mut(), |path| files::make(path))
}
extern "C" fn files_urls(object: Id, _: Sel) -> Id {
    let all: Vec<Id> = files_of(object).chosen.borrow().iter().map(|path| files::make(path)).collect();
    list::make(&all)
}
extern "C" fn files_name(object: Id, _: Sel) -> Id {
    files_of(object).chosen.borrow().first().map_or(null_mut(), |path| text::make(path))
}
extern "C" fn files_names(object: Id, _: Sel) -> Id {
    let all: Vec<Id> = files_of(object).chosen.borrow().iter().map(|path| text::make(path)).collect();
    list::make(&all)
}
extern "C" fn files_folder(object: Id, _: Sel) -> Id {
    files::make(&files_of(object).folder.borrow())
}
extern "C" fn files_folder_path(object: Id, _: Sel) -> Id {
    text::make(&files_of(object).folder.borrow())
}
fn set_folder(object: Id, path: String) {
    if files::kind(&path) == Some(true) {
        *files_of(object).folder.borrow_mut() = path;
        if files_of(object).built.get() {
            files_read(object);
        }
    }
}
extern "C" fn files_set_folder(object: Id, _: Sel, url: Id) {
    if !url.is_null() {
        set_folder(object, files::path_of(url));
    }
}
extern "C" fn files_set_folder_path(object: Id, _: Sel, path: Id) {
    set_folder(object, text::shown(path));
}
extern "C" fn files_typed(object: Id, _: Sel) -> Id {
    let own = files_of(object).name.get();
    if own.is_null() { text::make("") } else { send!(own, "stringValue") }
}
extern "C" fn files_set_typed(object: Id, _: Sel, name: Id) {
    let it = files_of(object);
    if it.name.get().is_null() {
        let new = objc::new("NSTextField");
        it.name.set(new);
        objc::release(new);
    }
    send!(it.name.get(), "setStringValue:", name; ());
}
macro_rules! of_files {
    ($($get:ident $set:ident $field:ident $how:ident $kind:ty;)*) => {$(
        extern "C" fn $get(object: Id, _: Sel) -> $kind {
            files_of(object).$field.get()
        }
        extern "C" fn $set(object: Id, _: Sel, value: $kind) {
            files_of(object).$field.$how(value);
        }
    )*};
}
of_files! {
    files_kinds files_set_kinds kinds set_copy Id;
    files_others files_set_others others set bool;
    files_hidden files_set_hidden hidden set bool;
    files_prompt files_set_prompt prompt set_copy Id;
    files_message files_set_message message set_copy Id;
    files_more files_set_more more set Id;
    files_delegate files_set_delegate delegate set Id;
    files_many files_set_many many set bool;
    folders_may folders_set_may folders set bool;
}
extern "C" fn files_may(object: Id, _: Sel) -> bool {
    files_of(object).files.get().unwrap_or(true)
}
extern "C" fn files_set_may(object: Id, _: Sel, is: bool) {
    files_of(object).files.set(Some(is));
}

// Colours.

fn colours(object: Id) -> &'static Colours {
    kept::<Colours>(object)
}
/// The panel there is one of, once somebody wants it.
fn colour_panel() -> Id {
    static ONE: core::sync::atomic::AtomicPtr<u8> = core::sync::atomic::AtomicPtr::new(null_mut());
    let known = ONE.load(core::sync::atomic::Ordering::Acquire);
    if !known.is_null() {
        return known;
    }
    let new = new_window(objc::class("NSColorPanel").cast(), Size { width: 300., height: 262. }, "Colors");
    ONE.store(new, core::sync::atomic::Ordering::Release);
    let it = colours(new);
    it.colour.set(colour::of(0xffffff));
    it.always.set(true);
    let well = objc::autorelease(objc::new("NSColorWell"));
    send!(well, "setEnabled:", false; ());
    it.bars.borrow_mut().push(Held::with(into(new, well, Rect::new(16., 214., 268., 34.))));
    for (n, name) in ["Red", "Green", "Blue", "Opacity"].into_iter().enumerate() {
        let y = 180. - 28. * n as f64;
        let title = into(new, field::label(name), Rect::new(16., y, 56., 18.));
        let bar = objc::autorelease(objc::new("NSSlider"));
        send!(bar, "setTarget:", new; ());
        send!(bar, "setAction:", sel!("wolfSlid:"); ());
        send!(bar, "setContinuous:", true; ());
        it.bars.borrow_mut().push(Held::with(into(new, bar, Rect::new(76., y - 1., 208., 20.))));
        if n == 3 {
            it.bars.borrow_mut().push(Held::with(title));
        }
    }
    into(new, field::label("Code:"), Rect::new(16., 62., 56., 18.));
    let code = objc::autorelease(objc::new("NSTextField"));
    send!(code, "setTarget:", new; ());
    send!(code, "setAction:", sel!("wolfCode:"); ());
    it.code.set(into(new, code, Rect::new(76., 60., 100., 23.)));
    // Colours one often wants.
    for (n, rgb) in [0x000000, 0x7f7f7f, 0xffffff, 0xd9483b, 0xf2a33a, 0xf7d54a, 0x4caf50, 0x2fa8a0, 0x2f6fe0, 0x7b4fd0, 0xd64f9a, 0x8a5a34].into_iter().enumerate() {
        let one = objc::autorelease(objc::new("NSButton"));
        let image = objc::autorelease(send!(send!(objc::class("NSImage").cast(), "alloc"), "initWithSize:", Size { width: 18., height: 18. }));
        send!(image, "lockFocus"; ());
        colour::fill(&colour::round(Rect::new(0., 0., 18., 18.), 3.), colour::ink(look::EDGE));
        colour::fill(&colour::round(Rect::new(1., 1., 16., 16.), 2.), colour::ink(rgb));
        send!(image, "unlockFocus"; ());
        send!(one, "setImage:", image; ());
        send!(one, "setImagePosition:", 1usize; ());
        send!(one, "setBordered:", false; ());
        send!(one, "setTag:", rgb as isize; ());
        send!(one, "setTarget:", new; ());
        send!(one, "setAction:", sel!("wolfSlid:"); ());
        into(new, one, Rect::new(16. + 22.5 * n as f64, 20., 20., 20.));
    }
    show_ink(new);
    new
}
extern "C" fn shared_colours(_: Id, _: Sel) -> Id {
    colour_panel()
}
/// The controls show what the colour is.
fn show_ink(object: Id) {
    let it = colours(object);
    let ink = colour::colour(it.colour.get());
    let bars: Vec<Id> = it.bars.borrow().iter().map(Held::get).collect();
    send!(bars[0], "setColor:", it.colour.get(); ());
    for (bar, value) in bars[1..5].iter().zip([ink.red, ink.green, ink.blue, ink.alpha]) {
        send!(*bar, "setDoubleValue:", value; ());
    }
    for one in &bars[4..6] {
        send!(*one, "setHidden:", !it.alpha.get(); ());
    }
    let byte = |part: f64| (part.clamp(0., 1.) * 255. + 0.5) as u8;
    send!(it.code.get(), "setStringValue:", text::make(&format!("#{:02X}{:02X}{:02X}", byte(ink.red), byte(ink.green), byte(ink.blue))); ());
}
extern "C" fn ink(object: Id, _: Sel) -> Id {
    colours(object).colour.get()
}
extern "C" fn set_ink(object: Id, _: Sel, new: Id) {
    if !new.is_null() {
        colours(object).colour.set(new);
        show_ink(object);
    }
}
/// Tell those that are to have the colour.
fn say_ink(object: Id) {
    let it = colours(object);
    show_ink(object);
    note::say("NSColorPanelColorDidChangeNotification", object);
    let wells: Vec<usize> = it.wells.borrow().clone();
    for well in &wells {
        send!(*well as Id, "setColor:", it.colour.get(); ());
        control::act(*well as Id);
    }
    if it.action.get() != 0 {
        app::act(it.action.get() as Sel, it.target.get(), object);
    }
    if wells.is_empty() {
        app::act(sel!("changeColor:"), null_mut(), object);
    }
}
extern "C" fn slid(object: Id, _: Sel, from: Id) {
    let it = colours(object);
    let new = if objc::is_kind(from, objc::class("NSButton")) {
        Colour { alpha: colour::colour(it.colour.get()).alpha, ..colour::ink(send!(from, "tag"; isize) as u32) }
    } else {
        let bars = it.bars.borrow();
        let of = |n: usize| send!(bars[n].get(), "doubleValue"; f64);
        Colour::new(of(1), of(2), of(3), if it.alpha.get() { of(4) } else { 1. })
    };
    it.colour.set(colour::make(new));
    say_ink(object);
}
extern "C" fn coded(object: Id, _: Sel, _: Id) {
    let it = colours(object);
    let code = text::shown(send!(it.code.get(), "stringValue"));
    if let Some(rgb) = u32::from_str_radix(code.trim().trim_start_matches('#'), 16).ok().filter(|&rgb| rgb < 1 << 24) {
        it.colour.set(colour::make(Colour { alpha: colour::colour(it.colour.get()).alpha, ..colour::ink(rgb) }));
        say_ink(object);
    } else {
        show_ink(object);
    }
}
extern "C" fn with_alpha(object: Id, _: Sel) -> bool {
    colours(object).alpha.get()
}
extern "C" fn set_with_alpha(object: Id, _: Sel, is: bool) {
    colours(object).alpha.set(is);
    show_ink(object);
}
extern "C" fn alpha(object: Id, _: Sel) -> f64 {
    colour::colour(colours(object).colour.get()).alpha
}
extern "C" fn always(object: Id, _: Sel) -> bool {
    colours(object).always.get()
}
extern "C" fn set_always(object: Id, _: Sel, is: bool) {
    colours(object).always.set(is);
}
extern "C" fn set_target(object: Id, _: Sel, who: Id) {
    colours(object).target.set(who);
}
extern "C" fn set_action(object: Id, _: Sel, what: Sel) {
    colours(object).action.set(what as usize);
}
/// A well has the panel now, alone.
pub fn colours_for(well: Id) {
    let panel = colour_panel();
    let it = colours(panel);
    for old in it.wells.take() {
        if old != well as usize {
            send!(old as Id, "deactivate"; ());
        }
    }
    it.wells.borrow_mut().push(well as usize);
    set_ink(panel, core::ptr::null(), send!(well, "color"));
    window::front(panel);
}
pub fn colours_not_for(well: Id) {
    colours(colour_panel()).wells.borrow_mut().retain(|&one| one != well as usize);
}
fn colours_done(object: Id) {
    for well in colours(object).wells.take() {
        send!(well as Id, "deactivate"; ());
    }
}
extern "C" fn colours_close(object: Id, name: Sel) {
    colours_done(object);
    window::close(object, name);
}
extern "C" fn colours_away(object: Id, _: Sel, _: Id) {
    colours_done(object);
    window::hide(object);
}

// Fonts.

fn fonts(object: Id) -> &'static Fonts {
    kept::<Fonts>(object)
}
static PANEL_KIND: core::sync::atomic::AtomicPtr<u8> = core::sync::atomic::AtomicPtr::new(null_mut());
static MANAGER_KIND: core::sync::atomic::AtomicPtr<u8> = core::sync::atomic::AtomicPtr::new(null_mut());
extern "C" fn set_panel_kind(_: Id, _: Sel, class: Id) {
    PANEL_KIND.store(class, core::sync::atomic::Ordering::Release);
}
extern "C" fn set_manager_kind(_: Id, _: Sel, class: Id) {
    MANAGER_KIND.store(class, core::sync::atomic::Ordering::Release);
}
fn kind_or(kind: &core::sync::atomic::AtomicPtr<u8>, usual: &str) -> Id {
    let own = kind.load(core::sync::atomic::Ordering::Acquire);
    if own.is_null() { objc::class(usual).cast() } else { own }
}
extern "C" fn shared_fonts(_: Id, _: Sel) -> Id {
    static ONE: core::sync::atomic::AtomicPtr<u8> = core::sync::atomic::AtomicPtr::new(null_mut());
    let known = ONE.load(core::sync::atomic::Ordering::Acquire);
    if !known.is_null() {
        return known;
    }
    let new = new_window(kind_or(&PANEL_KIND, "NSFontPanel"), Size { width: 340., height: 180. }, "Fonts");
    ONE.store(new, core::sync::atomic::Ordering::Release);
    let it = fonts(new);
    let pop = |titles: Id, r: Rect| {
        let one = objc::autorelease(send!(send!(objc::class("NSPopUpButton").cast(), "alloc"), "initWithFrame:pullsDown:", r, false));
        send!(one, "addItemsWithTitles:", titles; ());
        send!(one, "setTarget:", new; ());
        send!(one, "setAction:", sel!("wolfFont:"); ());
        into(new, one, r)
    };
    into(new, field::label("Family:"), Rect::new(16., 142., 56., 18.));
    it.families.set(pop(letters::family_list(), Rect::new(76., 138., 248., 25.)));
    into(new, field::label("Style:"), Rect::new(16., 110., 56., 18.));
    let styles: Vec<Id> = ["Regular", "Bold", "Italic", "Bold Italic"].into_iter().map(text::make).collect();
    it.styles.set(pop(list::make(&styles), Rect::new(76., 106., 130., 25.)));
    into(new, field::label("Size:"), Rect::new(214., 110., 36., 18.));
    let sizes = objc::autorelease(send!(send!(objc::class("NSComboBox").cast(), "alloc"), "initWithFrame:", Rect::new(252., 106., 72., 25.)));
    for size in [9, 10, 11, 12, 13, 14, 18, 24, 36, 48, 64, 72] {
        send!(sizes, "addItemWithObjectValue:", found::number::whole(size); ());
    }
    send!(sizes, "setTarget:", new; ());
    send!(sizes, "setAction:", sel!("wolfFont:"); ());
    it.size.set(into(new, sizes, Rect::new(252., 106., 72., 25.)));
    let sample = field::label("The quick brown fox");
    send!(sample, "setAlignment:", 2usize; ());
    it.sample.set(into(new, sample, Rect::new(16., 14., 308., 80.)));
    set_panel_font(new, core::ptr::null(), letters::system(13.), false);
    new
}
extern "C" fn set_panel_font(object: Id, _: Sel, font: Id, _: bool) {
    let it = fonts(object);
    if font.is_null() {
        return;
    }
    it.font.set(font);
    let look = letters::look_of(font);
    send!(it.families.get(), "selectItemWithTitle:", send!(font, "familyName"); ());
    send!(it.styles.get(), "selectItemAtIndex:", isize::from(look.bold) + 2 * isize::from(look.slanted); ());
    send!(it.size.get(), "setDoubleValue:", look.em; ());
    send!(it.sample.get(), "setFont:", font; ());
}
extern "C" fn font_chosen(object: Id, name: Sel, _: Id) {
    let it = fonts(object);
    let style = send!(it.styles.get(), "indexOfSelectedItem"; isize).max(0);
    let size = send!(it.size.get(), "doubleValue"; f64);
    let old = letters::look_of(it.font.get());
    let look = wolfos_cocoa::letters::Look { em: if size > 0. { size.clamp(1., 512.) } else { old.em }, bold: style & 1 != 0, slanted: style & 2 != 0, fixed: send!(it.families.get(), "indexOfSelectedItem"; isize) == 1, ..old };
    let new = letters::font(look);
    set_panel_font(object, name, new, false);
    let manager = shared_manager(null_mut(), name);
    kept::<Manager>(manager).how.set(Change::Panel);
    manager_act(manager, name);
}
extern "C" fn panel_convert(object: Id, _: Sel, _: Id) -> Id {
    fonts(object).font.get()
}
extern "C" fn fonts_enabled(object: Id, _: Sel) -> bool {
    fonts(object).enabled.get().unwrap_or(true)
}
extern "C" fn fonts_set_enabled(object: Id, _: Sel, is: bool) {
    fonts(object).enabled.set(Some(is));
}
extern "C" fn fonts_more(object: Id, _: Sel) -> Id {
    fonts(object).more.get()
}
extern "C" fn fonts_set_more(object: Id, _: Sel, more: Id) {
    fonts(object).more.set(more);
}
fn manager(object: Id) -> &'static Manager {
    kept::<Manager>(object)
}
extern "C" fn shared_manager(_: Id, _: Sel) -> Id {
    static ONE: core::sync::atomic::AtomicPtr<u8> = core::sync::atomic::AtomicPtr::new(null_mut());
    let known = ONE.load(core::sync::atomic::Ordering::Acquire);
    if !known.is_null() {
        return known;
    }
    let new = send!(send!(kind_or(&MANAGER_KIND, "NSFontManager"), "alloc"), "init");
    manager(new).action.set(sel!("changeFont:") as usize);
    ONE.store(new, core::sync::atomic::Ordering::Release);
    new
}
extern "C" fn manager_font(object: Id, _: Sel) -> Id {
    manager(object).font.get()
}
extern "C" fn manager_set_font(object: Id, name: Sel, font: Id, many: bool) {
    manager(object).font.set(font);
    manager(object).many.set(many);
    set_panel_font(shared_fonts(null_mut(), name), name, font, many);
}
extern "C" fn manager_looks(_: Id, _: Sel, _: Id, _: bool) {}
extern "C" fn manager_many(object: Id, _: Sel) -> bool {
    manager(object).many.get()
}
extern "C" fn manager_panel(_: Id, name: Sel, _: bool) -> Id {
    shared_fonts(null_mut(), name)
}
extern "C" fn manager_front(_: Id, name: Sel, _: Id) {
    window::front(shared_fonts(null_mut(), name));
}
extern "C" fn manager_target(object: Id, _: Sel) -> Id {
    manager(object).target.get()
}
extern "C" fn manager_set_target(object: Id, _: Sel, who: Id) {
    manager(object).target.set(who);
}
extern "C" fn manager_action(object: Id, _: Sel) -> Sel {
    manager(object).action.get() as Sel
}
extern "C" fn manager_set_action(object: Id, _: Sel, what: Sel) {
    manager(object).action.set(what as usize);
}
extern "C" fn manager_act(object: Id, _: Sel) -> bool {
    app::act(manager(object).action.get() as Sel, manager(object).target.get(), object)
}
extern "C" fn manager_enabled(object: Id, _: Sel) -> bool {
    manager(object).enabled.get().unwrap_or(true)
}
extern "C" fn manager_set_enabled(object: Id, _: Sel, is: bool) {
    manager(object).enabled.set(Some(is));
}
fn tag(from: Id) -> usize {
    if from.is_null() || !objc::responds(from, sel!("tag")) { 0 } else { send!(from, "tag"; usize) }
}
extern "C" fn manager_with(object: Id, name: Sel, from: Id) {
    manager(object).how.set(Change::With(tag(from)));
    manager_act(object, name);
}
extern "C" fn manager_without(object: Id, name: Sel, from: Id) {
    manager(object).how.set(Change::Without(tag(from)));
    manager_act(object, name);
}
/// `NSFontAction`: 3 larger, 4 smaller.
extern "C" fn manager_change(object: Id, name: Sel, from: Id) {
    manager(object).how.set(match tag(from) {
        3 => Change::Larger,
        4 => Change::Smaller,
        _ => Change::Panel,
    });
    manager_act(object, name);
}
fn with_traits(font: Id, bits: usize, on: bool) -> Id {
    let mut look = letters::look_of(font);
    // `NSFontTraitMask`: 1 italic, 2 bold, 0x400 all letters as wide.
    if bits & 1 != 0 {
        look.slanted = on;
    }
    if bits & 2 != 0 {
        look.bold = on;
    }
    if on && bits & 4 != 0 {
        look.bold = false;
    }
    if on && bits & 0x0100_0000 != 0 {
        look.slanted = false;
    }
    if bits & 0x400 != 0 {
        look.fixed = on;
    }
    letters::font(look)
}
extern "C" fn convert(object: Id, name: Sel, font: Id) -> Id {
    let em = letters::look_of(font).em;
    match manager(object).how.get() {
        Change::Panel => send!(shared_fonts(null_mut::<u8>(), name), "panelConvertFont:", font),
        Change::Larger => to_size(object, name, font, em + 1.),
        Change::Smaller => to_size(object, name, font, (em - 1.).max(1.)),
        Change::With(bits) => with_traits(font, bits, true),
        Change::Without(bits) => with_traits(font, bits, false),
    }
}
/// 1 slanted, 2 bold, 0x400 with letters that are all as wide.
extern "C" fn names_with(_: Id, _: Sel, traits: usize) -> Id {
    list::make(&[send!(letters::font(wolfos_cocoa::letters::Look { em: 12., slanted: traits & 1 != 0, bold: traits & 2 != 0, fixed: traits & 0x400 != 0, ..Default::default() }), "fontName")])
}
extern "C" fn all_families(_: Id, _: Sel) -> Id {
    letters::family_list()
}
extern "C" fn members(_: Id, _: Sel, family: Id) -> Id {
    let fixed = text::shown(family).contains("Mono");
    let all: Vec<Id> = [("Regular", false, false), ("Bold", true, false), ("Italic", false, true), ("Bold Italic", true, true)].into_iter().map(|(name, bold, slant)| {
        let font = letters::font(wolfos_cocoa::letters::Look { em: 12., bold, slanted: slant, fixed, ..Default::default() });
        list::make(&[send!(font, "fontName"), text::make(name), found::number::whole(if bold { 9 } else { 5 }), found::number::whole(i64::from(slant) | i64::from(bold) << 1)])
    }).collect();
    list::make(&all)
}
extern "C" fn traits(_: Id, _: Sel, font: Id) -> usize {
    let look = letters::look_of(font);
    usize::from(look.slanted) | if look.bold { 2 } else { 4 } | if look.fixed { 0x400 } else { 0 }
}
extern "C" fn weight(_: Id, _: Sel, font: Id) -> isize {
    if letters::look_of(font).bold { 9 } else { 5 }
}
extern "C" fn font_with(_: Id, _: Sel, family: Id, bits: usize, weight: isize, size: f64) -> Id {
    letters::font(wolfos_cocoa::letters::Look { em: size, bold: bits & 2 != 0 || weight >= 8, slanted: bits & 1 != 0, fixed: text::shown(family).contains("Mono"), ..Default::default() })
}
extern "C" fn to_size(_: Id, _: Sel, font: Id, size: f64) -> Id {
    letters::font(wolfos_cocoa::letters::Look { em: size, ..letters::look_of(font) })
}
extern "C" fn to_have(_: Id, _: Sel, font: Id, bits: usize) -> Id {
    with_traits(font, bits, true)
}
extern "C" fn to_lose(_: Id, _: Sel, font: Id, bits: usize) -> Id {
    with_traits(font, bits, false)
}
extern "C" fn to_family(_: Id, _: Sel, font: Id, family: Id) -> Id {
    letters::font(wolfos_cocoa::letters::Look { fixed: text::shown(family).contains("Mono"), ..letters::look_of(font) })
}
extern "C" fn to_weight(_: Id, _: Sel, up: bool, font: Id) -> Id {
    letters::font(wolfos_cocoa::letters::Look { bold: up, ..letters::look_of(font) })
}
extern "C" fn local_name(_: Id, _: Sel, family: Id, _: Id) -> Id {
    family
}
