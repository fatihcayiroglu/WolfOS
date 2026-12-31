//! `NSUndoManager`: what takes back what was done, in groups (ADR-0582).

use alloc::{format, string::String, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use super::{Held, note, raise, text};
use crate::{
    block, dispatch,
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
};

/// One thing that is done to take another back. Whom it is told is not held.
struct Act {
    target: Id,
    /// An invocation, or a block that takes the target, or null.
    what: Held,
    is_block: bool,
    name: Sel,
    with: Held,
}
#[derive(Default)]
struct Group {
    name: String,
    acts: Vec<Act>,
}
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Doing {
    #[default]
    Nothing,
    Undo,
    Redo,
}
#[derive(Default)]
struct Manager {
    undo: RefCell<Vec<Group>>,
    redo: RefCell<Vec<Group>>,
    /// Those that are open, the outermost first.
    open: RefCell<Vec<Group>>,
    doing: Cell<Doing>,
    off: Cell<usize>,
    most: Cell<usize>,
    not_by_event: Cell<bool>,
    /// The outermost was opened by the first of an event, and ends with it.
    of_event: Cell<bool>,
}
keeps!(Manager);
#[derive(Default)]
struct Recorder {
    manager: Held,
    target: Cell<usize>,
}
keeps!(Recorder);

pub const CLASSES: &[Own] = &[
    Own { name: "NSUndoManager", parent: "NSObject", keeps: keeping::<Manager>(), does: does! {
        "registerUndoWithTarget:selector:object:" add; "registerUndoWithTarget:handler:" add_block; "prepareWithInvocationTarget:" recorder;
        "beginUndoGrouping" begin; "endUndoGrouping" end; "groupingLevel" level; "groupsByEvent" by_event; "setGroupsByEvent:" set_by_event;
        "disableUndoRegistration" turn_off; "enableUndoRegistration" turn_on; "isUndoRegistrationEnabled" is_on; "levelsOfUndo" most; "setLevelsOfUndo:" set_most;
        "undo" undo; "undoNestedGroup" undo_group; "redo" redo; "canUndo" can_undo; "canRedo" can_redo; "isUndoing" is_undoing; "isRedoing" is_redoing;
        "removeAllActions" remove_all; "removeAllActionsWithTarget:" remove_of; "setActionName:" set_name; "undoActionName" undo_name; "redoActionName" redo_name;
        "undoMenuItemTitle" undo_title; "redoMenuItemTitle" redo_title; "undoMenuTitleForUndoActionName:" undo_title_for; "redoMenuTitleForUndoActionName:" redo_title_for;
        "runLoopModes" super::none; "setRunLoopModes:" ignored; "setActionIsDiscardable:" ignored;
    }, class_does: &[] },
    // Takes the next message in the place of the target.
    Own { name: "WolfUndoRecorder", parent: "NSProxy", keeps: keeping::<Recorder>(), does: does! { "methodSignatureForSelector:" signature; "forwardInvocation:" record; }, class_does: &[] },
];

extern "C" fn ignored(_: Id, _: Sel, _: usize) {}
fn it(object: Id) -> &'static Manager {
    kept::<Manager>(object)
}
fn tell(object: Id, what: &str) {
    note::say(&format!("NSUndoManager{what}Notification"), object);
}
fn put(object: Id, act: Act) {
    let it = it(object);
    if it.off.get() != 0 {
        return;
    }
    if it.open.borrow().is_empty() {
        if it.not_by_event.get() || it.doing.get() != Doing::Nothing {
            raise("NSInternalInconsistencyException", "must begin a group before registering undo");
        }
        begin(object, core::ptr::null());
        it.of_event.set(true);
        // It ends when the first thread is done with what it does now.
        dispatch::later_f(dispatch::main_queue(), objc::retain(object), event_over);
    }
    if it.doing.get() == Doing::Nothing {
        it.redo.take();
    }
    if let Some(group) = it.open.borrow_mut().last_mut() {
        group.acts.push(act);
    }
}
extern "C" fn event_over(object: *mut u8) {
    if it(object).of_event.get() {
        close_event(object);
    }
    objc::release(object);
}
fn close_event(object: Id) {
    let it = it(object);
    it.of_event.set(false);
    while !it.open.borrow().is_empty() {
        end(object, core::ptr::null());
    }
}
extern "C" fn add(object: Id, _: Sel, target: Id, name: Sel, with: Id) {
    put(object, Act { target, what: Held::default(), is_block: false, name, with: Held::with(with) });
}
extern "C" fn add_block(object: Id, _: Sel, target: Id, what: Id) {
    let kept = Held::default();
    kept.set_copy(what);
    put(object, Act { target, what: kept, is_block: true, name: core::ptr::null(), with: Held::default() });
}
extern "C" fn recorder(object: Id, _: Sel, target: Id) -> Id {
    let new = objc::create(objc::class("WolfUndoRecorder"), 0);
    let kept = kept::<Recorder>(new);
    kept.manager.set(object);
    kept.target.set(target as usize);
    objc::autorelease(new)
}
extern "C" fn signature(object: Id, _: Sel, name: Sel) -> Id {
    send!(kept::<Recorder>(object).target.get() as Id, "methodSignatureForSelector:", name)
}
extern "C" fn record(object: Id, _: Sel, what: Id) {
    let it = kept::<Recorder>(object);
    let target = it.target.get() as Id;
    // What it is given is held, the target is not.
    send!(what, "setTarget:", null_mut::<u8>(); ());
    send!(what, "retainArguments"; ());
    put(it.manager.get(), Act { target, what: Held::with(what), is_block: false, name: core::ptr::null(), with: Held::default() });
}

// Groups.

extern "C" fn begin(object: Id, _: Sel) {
    let it = it(object);
    tell(object, "Checkpoint");
    it.open.borrow_mut().push(Group::default());
    tell(object, "DidOpenUndoGroup");
}
extern "C" fn end(object: Id, _: Sel) {
    let it = it(object);
    if it.open.borrow().is_empty() {
        raise("NSInternalInconsistencyException", "endUndoGrouping called with no matching begin");
    }
    tell(object, "Checkpoint");
    tell(object, "WillCloseUndoGroup");
    let Some(group) = it.open.borrow_mut().pop() else { return };
    let mut open = it.open.borrow_mut();
    if let Some(outer) = open.last_mut() {
        if outer.name.is_empty() {
            outer.name = group.name;
        }
        outer.acts.extend(group.acts);
        drop(open);
    } else {
        drop(open);
        // One in which nothing was done takes nothing back.
        if !group.acts.is_empty() {
            let mut all = if it.doing.get() == Doing::Undo { it.redo.borrow_mut() } else { it.undo.borrow_mut() };
            all.push(group);
            let most = it.most.get();
            let gone: Vec<Group> = if most != 0 && all.len() > most { let more = all.len() - most; all.drain(..more).collect() } else { Vec::new() };
            // What lets go of them may ask.
            drop(all);
            drop(gone);
        }
    }
    tell(object, "DidCloseUndoGroup");
}
extern "C" fn level(object: Id, _: Sel) -> isize {
    it(object).open.borrow().len() as isize
}
extern "C" fn by_event(object: Id, _: Sel) -> bool {
    !it(object).not_by_event.get()
}
extern "C" fn set_by_event(object: Id, _: Sel, is: bool) {
    it(object).not_by_event.set(!is);
}
extern "C" fn turn_off(object: Id, _: Sel) {
    let off = &it(object).off;
    off.set(off.get() + 1);
}
extern "C" fn turn_on(object: Id, _: Sel) {
    let off = &it(object).off;
    let Some(less) = off.get().checked_sub(1) else { raise("NSInternalInconsistencyException", "enableUndoRegistration may only be invoked with matching call to disableUndoRegistration") };
    off.set(less);
}
extern "C" fn is_on(object: Id, _: Sel) -> bool {
    it(object).off.get() == 0
}
extern "C" fn most(object: Id, _: Sel) -> usize {
    it(object).most.get()
}
extern "C" fn set_most(object: Id, _: Sel, most: usize) {
    let it = it(object);
    it.most.set(most);
    if most != 0 {
        for all in [&it.undo, &it.redo] {
            let gone: Vec<Group> = {
                let mut all = all.borrow_mut();
                let more = all.len().saturating_sub(most);
                all.drain(..more).collect()
            };
            drop(gone);
        }
    }
}

// Taking back.

fn take_back(object: Id, how: Doing) {
    let it = it(object);
    let (from, before, after) = if how == Doing::Undo { (&it.undo, "WillUndoChange", "DidUndoChange") } else { (&it.redo, "WillRedoChange", "DidRedoChange") };
    let Some(group) = from.borrow_mut().pop() else { return };
    objc::retain(object);
    tell(object, before);
    it.doing.set(how);
    begin(object, core::ptr::null());
    if let Some(open) = it.open.borrow_mut().last_mut() {
        open.name.clone_from(&group.name);
    }
    for act in group.acts.into_iter().rev() {
        if act.is_block {
            block::call_with(act.what.get(), act.target as usize);
        } else if act.what.get().is_null() {
            super::perform(act.target, act.name, act.name, act.with.get(), null_mut());
        } else {
            send!(act.what.get(), "invokeWithTarget:", act.target; ());
        }
    }
    end(object, core::ptr::null());
    it.doing.set(Doing::Nothing);
    tell(object, after);
    objc::release(object);
}
extern "C" fn undo(object: Id, name: Sel) {
    if it(object).of_event.get() {
        close_event(object);
    }
    if !it(object).open.borrow().is_empty() {
        raise("NSInternalInconsistencyException", "undo was called with too many nested undo groups");
    }
    undo_group(object, name);
}
extern "C" fn undo_group(object: Id, _: Sel) {
    tell(object, "Checkpoint");
    take_back(object, Doing::Undo);
}
extern "C" fn redo(object: Id, _: Sel) {
    tell(object, "Checkpoint");
    take_back(object, Doing::Redo);
}
extern "C" fn can_undo(object: Id, _: Sel) -> bool {
    let it = it(object);
    !it.undo.borrow().is_empty() || it.of_event.get() && it.open.borrow().iter().any(|group| !group.acts.is_empty())
}
extern "C" fn can_redo(object: Id, _: Sel) -> bool {
    tell(object, "Checkpoint");
    !it(object).redo.borrow().is_empty()
}
extern "C" fn is_undoing(object: Id, _: Sel) -> bool {
    it(object).doing.get() == Doing::Undo
}
extern "C" fn is_redoing(object: Id, _: Sel) -> bool {
    it(object).doing.get() == Doing::Redo
}
extern "C" fn remove_all(object: Id, _: Sel) {
    let it = it(object);
    let gone = (it.undo.take(), it.redo.take());
    // Who opened a group still ends it.
    let within: Vec<Vec<Act>> = it.open.borrow_mut().iter_mut().map(|group| core::mem::take(&mut group.acts)).collect();
    drop((gone, within));
}
extern "C" fn remove_of(object: Id, _: Sel, target: Id) {
    let it = it(object);
    let mut gone = Vec::new();
    for (all, keeps_empty) in [(&it.undo, false), (&it.redo, false), (&it.open, true)] {
        let mut all = all.borrow_mut();
        for group in &mut *all {
            let (of_it, others): (Vec<Act>, Vec<Act>) = core::mem::take(&mut group.acts).into_iter().partition(|act| act.target == target);
            group.acts = others;
            gone.extend(of_it);
        }
        all.retain(|group| keeps_empty || !group.acts.is_empty());
    }
    drop(gone);
}

// Names for a person.

extern "C" fn set_name(object: Id, _: Sel, name: Id) {
    let it = it(object);
    let name = text::shown(name);
    if let Some(group) = it.open.borrow_mut().first_mut() {
        group.name = name;
    } else if let Some(group) = it.undo.borrow_mut().last_mut() {
        group.name = name;
    }
}
fn name_of(object: Id, how: Doing) -> String {
    let it = it(object);
    if how == Doing::Undo
        && let Some(group) = it.open.borrow().first()
    {
        return group.name.clone();
    }
    let all = if how == Doing::Undo { it.undo.borrow() } else { it.redo.borrow() };
    all.last().map(|group| group.name.clone()).unwrap_or_default()
}
extern "C" fn undo_name(object: Id, _: Sel) -> Id {
    text::make(&name_of(object, Doing::Undo))
}
extern "C" fn redo_name(object: Id, _: Sel) -> Id {
    text::make(&name_of(object, Doing::Redo))
}
extern "C" fn undo_title(object: Id, name: Sel) -> Id {
    undo_title_for(object, name, undo_name(object, name))
}
extern "C" fn redo_title(object: Id, name: Sel) -> Id {
    redo_title_for(object, name, redo_name(object, name))
}
extern "C" fn undo_title_for(_: Id, _: Sel, name: Id) -> Id {
    text::make(format!("Undo {}", text::shown(name)).trim_end())
}
extern "C" fn redo_title_for(_: Id, _: Sel, name: Id) -> Id {
    text::make(format!("Redo {}", text::shown(name)).trim_end())
}

/// The outermost group is about to end, and something was done in it that is no way back.
pub fn ends_change(object: Id) -> bool {
    let it = it(object);
    let open = it.open.borrow();
    open.len() == 1 && !open[0].acts.is_empty() && it.doing.get() == Doing::Nothing
}
/// What a menu says for `undo:` or `redo:`, and whether it can be chosen.
pub fn in_menu(manager: Id, item: Id, is_undo: bool) -> bool {
    if manager.is_null() {
        return false;
    }
    let (title, can) = if is_undo { (send!(manager, "undoMenuItemTitle"), send!(manager, "canUndo"; bool)) } else { (send!(manager, "redoMenuItemTitle"), send!(manager, "canRedo"; bool)) };
    if objc::responds(item, sel!("setTitle:")) {
        send!(item, "setTitle:", title; ());
    }
    can
}
