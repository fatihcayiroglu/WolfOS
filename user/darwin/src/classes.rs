//! All classes there are here, parents first.

use crate::{
    block, dispatch,
    found::{self, dates, list, note, number, run, styled, table, text},
    objc::Own,
};

const ALL: &[&[Own]] = &[
    found::CLASSES, block::CLASSES, dispatch::CLASSES, text::CLASSES, list::CLASSES, table::CLASSES, number::CLASSES, dates::CLASSES, note::CLASSES, run::CLASSES, styled::CLASSES,
];

pub fn all() -> impl Iterator<Item = &'static Own> {
    ALL.iter().copied().flatten()
}
