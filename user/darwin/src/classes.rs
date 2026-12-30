//! All classes there are here, parents first.

use crate::{
    block, dispatch,
    draw::{self, letters},
    found::{self, dates, list, note, number, run, styled, table, text},
    objc::{Does, Own},
};

const ALL: &[&[Own]] = &[
    found::CLASSES, block::CLASSES, dispatch::CLASSES, text::CLASSES, list::CLASSES, table::CLASSES, number::CLASSES, dates::CLASSES, note::CLASSES, run::CLASSES, styled::CLASSES,
    draw::CLASSES, letters::CLASSES,
];

pub fn all() -> impl Iterator<Item = &'static Own> {
    ALL.iter().copied().flatten()
}

/// What classes can do besides, once all of them are there.
pub fn added() -> impl Iterator<Item = &'static (&'static str, &'static [Does])> {
    letters::ADDED.iter()
}
