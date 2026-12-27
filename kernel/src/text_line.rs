//! A line of text on the desktop, wherever it is not in a terminal's grid:
//! window titles, the bars and what programs write in their windows.

#[cfg(not(test))]
use crate::terminal_render;
#[cfg(test)]
use super::terminal_render;
use terminal_render::{CELL_W, glyph, has_glyph, paint_glyph, unicode_glyph};
use wolfos_model::paint::Painter;
use wolfos_model::unicode_text;

/// The most characters of a line of text.
const TEXT: usize = 256;

/// Write as much of `bytes`, as text, as `room` cells hold, its top-left
/// corner at (`x`, `y`), on the colour `ground`, or on what is there if that
/// is clear; the cells it takes.
pub fn text(painter: &mut Painter<'_, '_>, x: i32, y: i32, bytes: &[u8], room: usize, (colour, ground): (u32, u32)) -> usize {
    // Everything here is one line of a few words: plain ones need no more.
    if bytes.iter().all(|ch| (0x20..0x7f).contains(ch)) {
        for (n, &ch) in bytes.iter().take(room).enumerate() {
            paint_glyph(painter, x + (n * CELL_W) as i32, y, glyph(ch), colour);
        }
        return bytes.len().min(room);
    }
    let mut line = ['\0'; TEXT];
    let mut count = 0;
    for (to, ch) in line.iter_mut().zip(unicode_text::shown(bytes)) {
        *to = ch;
        count += 1;
    }
    let mut setter = painter.take_typesetter();
    if let Some(setter) = &mut setter {
        setter.begin();
    }
    let (mut from, mut used) = (0, 0);
    while from < count {
        let mut clusters = unicode_text::Clusters::new();
        let next = line[from..count].iter().enumerate().position(|(n, &ch)| clusters.begins(ch) && n != 0);
        let to = next.map_or(count, |n| from + n);
        let cells = unicode_text::cluster_width(line[from..to].iter().copied());
        if used + cells > room {
            break;
        }
        let one = unicode_text::composed(&line[from..to]).filter(|&ch| has_glyph(ch));
        match &mut setter {
            Some(setter) => {
                let cluster = one.as_ref().map_or(&line[from..to], core::slice::from_ref);
                setter.push(cluster, cells as u8, one.is_some(), (colour, ground, false));
            }
            // Without fonts, what there is a design for.
            None if cells != 0 => paint_glyph(painter, x + (used * CELL_W) as i32, y, &unicode_glyph(one.unwrap_or(line[from])), colour),
            None => {}
        }
        (from, used) = (to, used + cells);
    }
    if let Some(setter) = setter {
        setter.arrange();
        setter.draw(painter, x, y, |painter, x, ch, colour| paint_glyph(painter, x, y, &unicode_glyph(ch), colour));
        painter.put_typesetter(setter);
    }
    used
}
