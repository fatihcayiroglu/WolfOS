//! What has a window or a view of a program, and makes it when it is first asked for:
//! `NSWindowController` and `NSViewController` (ADR-0581).

use core::{cell::Cell, ptr::null_mut};
use wolfos_cocoa::shape::Size;

use super::{Known, document, nib, view};
use crate::{
    found::{Held, archive, list, text},
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
};

#[derive(Default)]
struct Holder {
    /// The window or the view.
    what: Held,
    nib: Held,
    bundle: Held,
    /// Who the file is for, if that is another; who it is that has this one.
    owner: Known,
    above: Known,
    object: Held,
    title: Held,
    name: Held,
    children: Held,
    is_loaded: Cell<bool>,
    is_loading: Cell<bool>,
    ends: Cell<bool>,
    stays: Cell<bool>,
    size: Cell<Size>,
}
keeps!(Holder);

pub const CLASSES: &[Own] = &[
    Own { name: "NSWindowController", parent: "NSResponder", keeps: keeping::<Holder>(), does: does! {
        "init" init_no_window; "initWithWindow:" init_window; "initWithWindowNibName:" init_named; "initWithWindowNibName:owner:" init_named_for; "initWithWindowNibPath:owner:" init_named_for; "window" window; "setWindow:" set_window; "loadWindow" load_window;
        "isWindowLoaded" is_loaded; "windowWillLoad" crate::block::nothing; "windowDidLoad" crate::block::nothing; "showWindow:" show; "close" close; "windowNibName" nib_name; "windowNibPath" nib_name; "owner" owner; "document" above;
        "setDocument:" set_above; "shouldCloseDocument" ends; "setShouldCloseDocument:" set_ends; "shouldCascadeWindows" cascades; "setShouldCascadeWindows:" set_cascades; "windowFrameAutosaveName" name; "setWindowFrameAutosaveName:" set_name;
        "windowTitleForDocumentDisplayName:" title_for; "synchronizeWindowTitleWithDocumentName" follow_title; "setDocumentEdited:" set_edited; "contentViewController" its_content; "setContentViewController:" set_its_content; "dismissController:" close_for;
    }, class_does: &[] },
    Own { name: "NSViewController", parent: "NSResponder", keeps: keeping::<Holder>(), does: does! {
        "init" init_no_view; "initWithNibName:bundle:" init_view; "initWithCoder:" read_view; "view" its_view; "setView:" set_view; "loadView" load_view; "viewDidLoad" crate::block::nothing; "isViewLoaded" is_loaded;
        "viewWillAppear" crate::block::nothing; "viewDidAppear" crate::block::nothing; "viewWillDisappear" crate::block::nothing; "viewDidDisappear" crate::block::nothing; "viewWillLayout" crate::block::nothing;
        "viewDidLayout" crate::block::nothing; "updateViewConstraints" crate::block::nothing; "representedObject" object; "setRepresentedObject:" set_object; "title" title; "setTitle:" set_title; "nibName" nib_name; "nibBundle" bundle;
        "identifier" name; "setIdentifier:" set_name; "parentViewController" above; "childViewControllers" children; "addChildViewController:" add_child; "removeFromParentViewController" leave; "preferredContentSize" size;
        "setPreferredContentSize:" set_size; "commitEditing" view::yes; "discardEditing" crate::block::nothing;
    }, class_does: &[] },
];

fn it(object: Id) -> &'static Holder {
    kept::<Holder>(object)
}
extern "C" fn is_loaded(object: Id, _: Sel) -> bool {
    !it(object).what.get().is_null()
}
extern "C" fn nib_name(object: Id, _: Sel) -> Id {
    it(object).nib.get()
}
extern "C" fn bundle(object: Id, _: Sel) -> Id {
    it(object).bundle.get()
}
extern "C" fn above(object: Id, _: Sel) -> Id {
    it(object).above.get()
}
extern "C" fn title(object: Id, _: Sel) -> Id {
    it(object).title.get()
}
extern "C" fn set_title(object: Id, _: Sel, new: Id) {
    it(object).title.set_copy(new);
}
extern "C" fn name(object: Id, _: Sel) -> Id {
    let name = it(object).name.get();
    if name.is_null() { text::make("") } else { name }
}
extern "C" fn set_name(object: Id, _: Sel, new: Id) {
    it(object).name.set_copy(new);
}
/// A file for one of a class has the class's name if nothing else is said, or that of a
/// parent the program has.
fn by_class(object: Id, bundle: Id, end: &str) -> Id {
    let mut class = objc::class_of(object);
    while !crate::classes::all().any(|own| own.name == objc::class_name(class)) {
        let name = objc::class_name(class);
        let name = name.rsplit('.').next().unwrap_or_default();
        for name in [name, name.strip_suffix(end).unwrap_or(name)] {
            if !send!(bundle, "pathForResource:ofType:", text::make(name), text::make("nib")).is_null() {
                return text::make(name);
            }
        }
        class = crate::raw::get(class).parent;
    }
    null_mut()
}
fn its_bundle(object: Id) -> Id {
    let own = it(object).bundle.get();
    if own.is_null() { send!(objc::class("NSBundle").cast(), "bundleForClass:", objc::class_of(object)) } else { own }
}

// Of a window.

// A program's own class may come here from its `init`, which is then not to be called
// again: those with less to say go to those with more.

extern "C" fn init_no_window(object: Id, _: Sel) -> Id {
    send!(object, "initWithWindow:", null_mut::<u8>())
}
extern "C" fn init_no_view(object: Id, _: Sel) -> Id {
    send!(object, "initWithNibName:bundle:", null_mut::<u8>(), null_mut::<u8>())
}
extern "C" fn init_window(object: Id, _: Sel, window: Id) -> Id {
    if !window.is_null() {
        set_window(object, core::ptr::null(), window);
        it(object).is_loaded.set(true);
    }
    object
}
extern "C" fn init_named(object: Id, name: Sel, nib: Id) -> Id {
    init_named_for(object, name, nib, object)
}
extern "C" fn init_named_for(object: Id, _: Sel, nib: Id, owner: Id) -> Id {
    // What a program's own classes begin with is that.
    let new = send!(object, "initWithWindow:", null_mut::<u8>());
    if !new.is_null() {
        it(new).nib.set_copy(nib);
        it(new).owner.set(if owner == object { new } else { owner });
    }
    new
}
extern "C" fn owner(object: Id, _: Sel) -> Id {
    let owner = it(object).owner.get();
    if owner.is_null() { object } else { owner }
}
extern "C" fn window(object: Id, _: Sel) -> Id {
    let own = it(object);
    // The class may give the name by itself.
    if own.what.get().is_null() && !own.is_loaded.get() && !own.is_loading.get() && !send!(object, "windowNibName").is_null() {
        own.is_loading.set(true);
        send!(object, "windowWillLoad"; ());
        document::loads(object, false);
        send!(object, "loadWindow"; ());
        own.is_loaded.set(true);
        own.is_loading.set(false);
        send!(object, "synchronizeWindowTitleWithDocumentName"; ());
        send!(object, "windowDidLoad"; ());
        document::loads(object, true);
    }
    own.what.get()
}
extern "C" fn load_window(object: Id, name: Sel) {
    let nib = text::shown(send!(object, "windowNibName"));
    let owner = owner(object, name);
    nib::load(its_bundle(object), &nib, owner, null_mut());
    // A document's file connects the window with the document.
    let window = document::window_from(owner);
    if it(object).what.get().is_null() && !window.is_null() {
        send!(object, "setWindow:", window; ());
    }
}
extern "C" fn set_window(object: Id, _: Sel, new: Id) {
    let own = it(object);
    let old = own.what.get();
    if old == new {
        return;
    }
    if !old.is_null() {
        objc::set(old, sel!("setWindowController:"), null_mut::<u8>());
    }
    own.what.set(new);
    if !new.is_null() {
        // As long as somebody has the window it does not end by being closed.
        send!(new, "setReleasedWhenClosed:", false; ());
        send!(new, "setWindowController:", object; ());
    }
}
extern "C" fn show(object: Id, _: Sel, from: Id) {
    let window = send!(object, "window");
    if !window.is_null() {
        send!(window, "makeKeyAndOrderFront:", from; ());
    }
}
extern "C" fn close(object: Id, _: Sel) {
    let window = it(object).what.get();
    if !window.is_null() {
        send!(window, "close"; ());
    }
}
extern "C" fn close_for(object: Id, name: Sel, _: Id) {
    close(object, name);
}
extern "C" fn set_above(object: Id, _: Sel, new: Id) {
    it(object).above.set(new);
    send!(object, "synchronizeWindowTitleWithDocumentName"; ());
}
extern "C" fn ends(object: Id, _: Sel) -> bool {
    it(object).ends.get()
}
extern "C" fn set_ends(object: Id, _: Sel, on: bool) {
    it(object).ends.set(on);
}
extern "C" fn cascades(object: Id, _: Sel) -> bool {
    !it(object).stays.get()
}
extern "C" fn set_cascades(object: Id, _: Sel, on: bool) {
    it(object).stays.set(!on);
}
extern "C" fn title_for(_: Id, _: Sel, name: Id) -> Id {
    name
}
extern "C" fn follow_title(object: Id, _: Sel) {
    let own = it(object);
    let (window, document) = (own.what.get(), own.above.get());
    if !window.is_null() && !document.is_null() && objc::responds(document, sel!("displayName")) {
        let title = send!(object, "windowTitleForDocumentDisplayName:", send!(document, "displayName"));
        if !title.is_null() {
            send!(window, "setTitle:", title; ());
        }
    }
}
extern "C" fn set_edited(object: Id, _: Sel, on: bool) {
    let window = it(object).what.get();
    if !window.is_null() {
        send!(window, "setDocumentEdited:", on; ());
    }
}

extern "C" fn its_content(object: Id, _: Sel) -> Id {
    let window = send!(object, "window");
    if window.is_null() { window } else { send!(window, "contentViewController") }
}
extern "C" fn set_its_content(object: Id, _: Sel, new: Id) {
    let window = send!(object, "window");
    if !window.is_null() {
        send!(window, "setContentViewController:", new; ());
    }
}

// Of a view.

extern "C" fn init_view(object: Id, _: Sel, nib: Id, bundle: Id) -> Id {
    it(object).nib.set_copy(nib);
    it(object).bundle.set(bundle);
    object
}
extern "C" fn read_view(object: Id, _: Sel, coder: Id) -> Id {
    let own = it(object);
    own.nib.set(archive::get(coder, "NSNibName"));
    own.title.set(archive::get(coder, "NSTitle"));
    own.bundle.set(archive::bundle_of(coder));
    object
}
extern "C" fn its_view(object: Id, _: Sel) -> Id {
    let own = it(object);
    if own.what.get().is_null() && !own.is_loading.replace(true) {
        send!(object, "loadView"; ());
        own.is_loading.set(false);
        if !own.what.get().is_null() && !own.is_loaded.replace(true) {
            send!(object, "viewDidLoad"; ());
        }
    }
    own.what.get()
}
extern "C" fn load_view(object: Id, _: Sel) {
    let bundle = its_bundle(object);
    let nib = send!(object, "nibName");
    let nib = if nib.is_null() { by_class(object, bundle, "Controller") } else { nib };
    if !nib.is_null() && !nib::load(bundle, &text::shown(nib), object, null_mut()) || it(object).what.get().is_null() {
        let new = objc::autorelease(objc::new("NSView"));
        send!(object, "setView:", new; ());
    }
}
extern "C" fn set_view(object: Id, _: Sel, new: Id) {
    it(object).what.set(new);
}
extern "C" fn object(object: Id, _: Sel) -> Id {
    it(object).object.get()
}
extern "C" fn set_object(object: Id, _: Sel, new: Id) {
    it(object).object.set(new);
}
extern "C" fn children(object: Id, _: Sel) -> Id {
    list::make(&list::items(it(object).children.get()))
}
extern "C" fn add_child(object: Id, _: Sel, new: Id) {
    let own = it(object);
    if own.children.get().is_null() {
        let all = objc::new("NSMutableArray");
        own.children.set(all);
        objc::release(all);
    }
    send!(own.children.get(), "addObject:", new; ());
    it(new).above.set(object);
}
extern "C" fn leave(object: Id, _: Sel) {
    let above = it(object).above.get();
    it(object).above.set(null_mut());
    if !above.is_null() {
        send!(it(above).children.get(), "removeObjectIdenticalTo:", object; ());
    }
}
extern "C" fn size(object: Id, _: Sel) -> Size {
    it(object).size.get()
}
extern "C" fn set_size(object: Id, _: Sel, size: Size) {
    it(object).size.set(size);
}
