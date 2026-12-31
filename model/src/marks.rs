//! What a row of one of WolfOS's own windows stands for besides its text
//! (ADR-0620): a sign before it, and at its end a switch, a slider, a share
//! or the accents. The windows say it, `sheet` in the kernel draws it.

use crate::icons::Icon;
use crate::theme::Accent;

/// What a row's value looks like, at the row's end.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mark {
    #[default]
    None,
    /// On or off.
    Switch(bool),
    /// A percentage that is set, and one that is measured.
    Slider(u8),
    Meter(u8),
    /// The accents, the one in use marked.
    Accents(Accent),
    /// Which page this is, of how many.
    Pages(u8, u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub sign: Option<Icon>,
    pub mark: Mark,
    /// The sign in the accent: a folder, or what is running.
    pub bright: bool,
}

/// The sign of a kind of file, as `file_kinds::kind` calls it.
pub fn sign_of(kind: &str) -> Icon {
    match kind {
        "folder" => Icon::Folder,
        "picture" => Icon::Picture,
        "sound" => Icon::Music,
        "program" => Icon::Program,
        "package" => Icon::Archive,
        _ => Icon::Text,
    }
}
