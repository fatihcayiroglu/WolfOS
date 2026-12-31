//! All classes there are here, parents first.

use crate::{
    block, dispatch,
    draw::{self, letters},
    found::{self, address, archive, bundle, calendar, dates, decimal, files, invoke, list, more, note, number, pattern, reading, run, styled, table, task, text, undo, units, work, xml},
    kit::{self, nib, writing},
    objc::{Does, Own},
};

const ALL: &[&[Own]] = &[
    found::CLASSES, block::CLASSES, dispatch::CLASSES, text::CLASSES, list::CLASSES, table::CLASSES, number::CLASSES, dates::CLASSES, calendar::CLASSES, note::CLASSES, run::CLASSES, styled::CLASSES,
    address::CLASSES, reading::CLASSES, pattern::CLASSES, decimal::CLASSES, files::CLASSES, bundle::CLASSES, archive::CLASSES, invoke::CLASSES, undo::CLASSES, units::CLASSES, xml::CLASSES, more::CLASSES, work::CLASSES, task::CLASSES,
    draw::CLASSES, letters::CLASSES,
];

pub fn all() -> impl Iterator<Item = &'static Own> {
    ALL.iter().chain(kit::CLASSES).copied().flatten()
}

/// What classes can do besides, once all of them are there.
pub fn added() -> impl Iterator<Item = &'static (&'static str, &'static [Does])> {
    archive::ADDED.iter().chain(invoke::ADDED).chain(reading::ADDED).chain(decimal::ADDED).chain(nib::ADDED).chain(kit::bind::ADDED).chain(letters::ADDED).chain(&[("NSTextField", writing::COMMANDS), ("NSText", writing::COMMANDS)])
}
