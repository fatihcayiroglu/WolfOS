//! Large libraries of our own, which are loaded like a program's when one asks
//! for them (ADR-0575).

use alloc::{vec, vec::Vec};

use wolfos_model::packed::{self, Models};
use wolfos_model::part_service::{PLUS, PLUS_SHORT};

/// Whether there is such a library.
pub fn has(name: &str) -> bool {
    name == "gdiplus.dll"
}
/// The file of a library by its small name.
pub fn of(name: &str) -> Option<Vec<u8>> {
    if !has(name) {
        return None;
    }
    let which = if cfg!(target_pointer_width = "64") { PLUS } else { PLUS_SHORT } as u32;
    let mut small = vec![0; wolfos::part_size(which).ok()? as usize];
    let mut at = 0;
    while at < small.len() {
        at += wolfos::part(which, at as u32, &mut small[at..]).ok().filter(|n| *n > 0)?;
    }
    let mut whole = vec![0; packed::length(&small)];
    let mut models = vec![0u16; size_of::<Models>() / 2];
    // SAFETY: nothing but numbers of 16 bits, and room for all of them.
    packed::unpack(&small, &mut whole, unsafe { &mut *models.as_mut_ptr().cast::<Models>() })?;
    Some(whole)
}
