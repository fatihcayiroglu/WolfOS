//! AppKit: windows, views and what people work with in them (ADR-0560).

use crate::objc::Own;

pub mod app;
pub mod bars;
pub mod boxes;
pub mod colour;
pub mod control;
pub mod desk;
pub mod document;
pub mod drag;
pub mod dates;
pub mod event;
pub mod field;
pub mod layout;
pub mod menu;
pub mod panel;
pub mod table;
pub mod view;
pub mod window;
pub mod writing;
pub mod bind;
pub mod holders;
pub mod nib;
pub mod segments;

pub const CLASSES: &[&[Own]] = &[
    colour::CLASSES, event::CLASSES, view::CLASSES, app::CLASSES, window::CLASSES, layout::CLASSES, menu::CLASSES, control::CLASSES, field::CLASSES, writing::CLASSES, bars::CLASSES, boxes::CLASSES, dates::CLASSES,
    table::CLASSES, panel::CLASSES, nib::CLASSES, bind::CLASSES, segments::CLASSES, holders::CLASSES, document::CLASSES, drag::CLASSES,
];

pub fn find_name(name: &str) -> Option<*const ()> {
    colour::find_name(name).or_else(|| app::find_name(name)).or_else(|| layout::find_name(name)).or_else(|| bind::find_name(name))
}

/// Messages that tell and set what objects keep: `get set field kind`.
macro_rules! props {
    ($keep:ty; $($get:ident $set:ident $field:ident $kind:ty;)*) => {$(
        pub extern "C" fn $get(object: $crate::objc::Id, _: $crate::objc::Sel) -> $kind {
            $crate::objc::kept::<$keep>(object).$field.get()
        }
        pub extern "C" fn $set(object: $crate::objc::Id, _: $crate::objc::Sel, value: $kind) {
            if $crate::objc::kept::<$keep>(object).$field.replace(value) != value {
                $crate::kit::view::changed(object);
            }
        }
    )*};
}
pub(crate) use props;
/// The same for other objects, which are kept too.
macro_rules! holds {
    ($keep:ty; $($get:ident $set:ident $field:ident $how:ident;)*) => {$(
        pub extern "C" fn $get(object: $crate::objc::Id, _: $crate::objc::Sel) -> $crate::objc::Id {
            $crate::objc::kept::<$keep>(object).$field.get()
        }
        pub extern "C" fn $set(object: $crate::objc::Id, _: $crate::objc::Sel, value: $crate::objc::Id) {
            $crate::objc::kept::<$keep>(object).$field.$how(value);
            $crate::kit::view::changed(object);
        }
    )*};
}
pub(crate) use holds;

/// Another object that is only known, not kept.
#[derive(Debug)]
pub struct Known(core::cell::Cell<crate::objc::Id>);
impl Default for Known {
    fn default() -> Self {
        Self(core::cell::Cell::new(core::ptr::null_mut()))
    }
}
impl Known {
    pub fn get(&self) -> crate::objc::Id {
        self.0.get()
    }
    pub fn set(&self, new: crate::objc::Id) {
        self.0.set(new);
    }
}
