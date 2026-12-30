//! AppKit: windows, views, controls and menus of programs for macOS, in
//! WolfOS's own looks (ADR-0560).

pub mod app;
pub mod bitmap;
pub mod date;
pub mod control;
pub mod event;
pub mod field;
pub mod holders;
pub mod layout;
pub mod menu;
pub mod panels;
pub mod table;
pub mod text;
pub mod things;
pub mod view;
pub mod window;

use core::cell::{RefCell, RefMut};

use crate::{
    found::{constant, on_main, raise, value},
    objc::{Id, Own, Sel},
};

/// Something only the program's first thread has, as AppKit wants it.
pub struct Main<T>(RefCell<T>);
// SAFETY: `get` lets no other thread have it.
unsafe impl<T> Sync for Main<T> {}
impl<T> Main<T> {
    pub const fn new(value: T) -> Self {
        Self(RefCell::new(value))
    }
    pub fn get(&self) -> RefMut<'_, T> {
        if !on_main() {
            raise("NSInternalInconsistencyException", "AppKit is for the main thread only.");
        }
        self.0.borrow_mut()
    }
}

/// Colours, as WolfOS's own programs have them.
pub mod look {
    pub const GROUND: u32 = 0xeef1f5;
    pub const FACE: u32 = 0xffffff;
    pub const HELD: u32 = 0xd5deea;
    pub const PAPER: u32 = 0xffffff;
    pub const EDGE: u32 = 0xb4bdc9;
    pub const INK: u32 = 0x1b2430;
    pub const FAINT: u32 = 0x5b6675;
    pub const OFF: u32 = 0x9aa4b1;
    pub const ACCENT: u32 = 0x1f6fd0;
    pub const CHOSEN: u32 = 0xb9d6f8;
    pub const BAR: u32 = 0xe2e7ee;
    pub const STRIPE: u32 = 0xf4f6f9;
}

pub extern "C" fn ignored(_: Id, _: Sel, _: usize) {}
pub extern "C" fn yes(_: Id, _: Sel) -> bool {
    true
}
pub extern "C" fn no(_: Id, _: Sel) -> bool {
    false
}
pub extern "C" fn nil(_: Id, _: Sel) -> Id {
    core::ptr::null_mut()
}

pub const CLASSES: &[&[Own]] = &[
    things::CLASSES, event::CLASSES, view::CLASSES, layout::CLASSES, window::CLASSES, menu::CLASSES, app::CLASSES, control::CLASSES, field::CLASSES, text::CLASSES, holders::CLASSES,
    date::CLASSES, panels::CLASSES, table::CLASSES, bitmap::CLASSES,
];

/// Names of notes, whose value is their name.
const NAMED: &[&str] = &[
    "NSWindowWillCloseNotification", "NSWindowDidResizeNotification", "NSWindowDidMoveNotification", "NSWindowDidBecomeKeyNotification", "NSWindowDidResignKeyNotification",
    "NSWindowDidBecomeMainNotification", "NSWindowDidResignMainNotification", "NSWindowDidExposeNotification", "NSWindowDidChangeOcclusionStateNotification", "NSWindowDidMiniaturizeNotification",
    "NSWindowDidDeminiaturizeNotification", "NSApplicationDidFinishLaunchingNotification", "NSApplicationWillFinishLaunchingNotification", "NSApplicationDidBecomeActiveNotification",
    "NSApplicationDidResignActiveNotification", "NSApplicationWillTerminateNotification", "NSApplicationDidChangeScreenParametersNotification", "NSViewFrameDidChangeNotification",
    "NSViewBoundsDidChangeNotification", "NSControlTextDidChangeNotification", "NSControlTextDidBeginEditingNotification", "NSControlTextDidEndEditingNotification", "NSTextDidChangeNotification",
    "NSTextDidBeginEditingNotification", "NSTextDidEndEditingNotification", "NSTextViewDidChangeSelectionNotification", "NSComboBoxSelectionDidChangeNotification",
    "NSComboBoxSelectionIsChangingNotification", "NSComboBoxWillPopUpNotification", "NSComboBoxWillDismissNotification", "NSModalPanelRunLoopMode", "NSPasteboardTypeString", "NSTableViewSelectionDidChangeNotification",
    "NSTableViewSelectionIsChangingNotification", "NSTableViewColumnDidMoveNotification", "NSTableViewColumnDidResizeNotification",
];

pub fn find_name(name: &str) -> Option<*const ()> {
    Some(match name {
        "_NSApp" => app::place(),
        "_NSAppKitVersionNumber" => value(1671.0f64),
        "_NSEventTrackingRunLoopMode" => constant("NSEventTrackingRunLoopMode"),
        // The constants have another value than their name.
        "_NSFontAttributeName" => constant("NSFont"),
        "_NSForegroundColorAttributeName" => constant("NSColor"),
        "_NSBackgroundColorAttributeName" => constant("NSBackgroundColor"),
        "_NSUnderlineStyleAttributeName" => constant("NSUnderline"),
        "_NSUnderlineColorAttributeName" => constant("NSUnderlineColor"),
        "_NSParagraphStyleAttributeName" => constant("NSParagraphStyle"),
        "_NSDeviceRGBColorSpace" | "_NSCalibratedRGBColorSpace" => constant(name.trim_start_matches('_')),
        _ => {
            let own = name.strip_prefix('_')?;
            if NAMED.contains(&own) {
                return Some(constant(own));
            }
            return things::find_name(name).or_else(|| app::find_name(name));
        }
    })
}
