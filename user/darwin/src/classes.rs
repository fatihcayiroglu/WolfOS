//! All classes there are here, parents first.

use crate::{
    block, dispatch,
    found::{self, address, dates, list, note, number, run, styled, table, text},
    graph, kit, lines,
    objc::Own,
};

const ALL: &[&[Own]] = &[
    found::CLASSES, block::CLASSES, dispatch::CLASSES, text::CLASSES, list::CLASSES, table::CLASSES, number::CLASSES, dates::CLASSES, note::CLASSES, run::CLASSES, styled::CLASSES, address::CLASSES, graph::CLASSES, lines::CLASSES,
];

pub fn all() -> impl Iterator<Item = &'static Own> {
    ALL.iter().chain(kit::CLASSES).copied().flatten()
}
