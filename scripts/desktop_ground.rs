//! The desktop with no window open, as the model draws it on this machine: the
//! emulator tests compare what a screen shows with it (scripts/desktop_look.py).
//!
//! `desktop_ground WIDTH HEIGHT PERCENT [STATUS TASKBAR]`: the pixels of the
//! screen, the units a pixel's hundred shows, and the heights of the bars at
//! the top and the bottom in units. Three bytes for each pixel go out.
//!
//! `desktop_ground WIDTH HEIGHT PERCENT STATUS TASKBAR EM NOTICE...`: the bar
//! at the top alone, once for each notice in it.
//!
//! `desktop_ground line WIDTH EM TEXT...`: each text in the middle of a card
//! so wide and 40 high, in bold.
use std::io::Write;
use wolfos_model::display_viewport::{Area, Viewport};
use wolfos_model::paint::{Glyphs, Map, POOL, Painter, SAMPLES, SLOTS};
use wolfos_model::theme::{Style, Theme};
use wolfos_model::typeset::{Letters, Typesetter};

const TILE: u32 = 256;
static FONTS: &[u8] = include_bytes!("../boot/wolf-fonts.ttc");

fn main() {
    let given: Vec<String> = std::env::args().skip(1).collect();
    if given.first().is_some_and(|word| word == "line") {
        return lines(&given[1..]);
    }
    let numbers: Vec<u32> = given.iter().take(6).map(|word| word.parse().expect("a number")).collect();
    let mut setter = Box::new(Typesetter::new());
    setter.load(FONTS);
    if given.len() < 7 {
        return screen(&numbers, None, &mut setter);
    }
    for notice in &given[6..] {
        screen(&numbers, Some(notice), &mut setter);
    }
}

/// As kernel/src/lock_screen.rs writes a line on its card.
fn lines(given: &[String]) {
    const HIGH: u32 = 40;
    let (width, em): (u32, u32) = (given[0].parse().expect("a width"), given[1].parse().expect("a size"));
    let mut setter = Box::new(Typesetter::new());
    setter.load(FONTS);
    let (mut slots, mut samples, mut pool) = (vec![None; SLOTS], vec![0; SAMPLES], vec![0; POOL]);
    let mut glyphs = Glyphs::new(&mut slots, &mut samples, &mut pool);
    glyphs.type_setter = Some(&mut setter);
    let map = Map::new(Viewport::scaled(1280, 800, 100).expect("a screen"), 0, 0);
    let tokens = Style::of(Theme::Dark).tokens();
    for text in &given[2..] {
        let mut pixels = vec![0; (width * HIGH) as usize];
        let mut painter = Painter::new(&mut pixels, map, Area { x: 0, y: 0, width, height: HIGH }, &mut glyphs).expect("a tile");
        painter.clear(tokens.surface);
        painter.enter(0, 0, width, HIGH);
        let own = painter.label_width(text, em).expect("a font");
        painter.label(((width as i32 - own as i32) / 2, 0), 34, own + 2, text, Letters { em, colour: tokens.ink, bold: true });
        let bytes: Vec<u8> = pixels.iter().flat_map(|pixel| pixel.to_be_bytes()[1..].to_vec()).collect();
        std::io::stdout().write_all(&bytes).expect("someone reads it");
    }
}

fn screen(given: &[u32], notice: Option<&str>, setter: &mut Typesetter) {
    let (width, height, percent) = (given[0], given[1], given[2]);
    let view = Viewport::scaled(width.into(), height.into(), percent as u16).expect("a screen the desktop can use");
    let (wide, high) = view.logical_size();
    let style = Style::of(Theme::Dark);
    let map = Map::new(view, 0, 0);
    let (mut slots, mut samples, mut pool) = (vec![None; SLOTS], vec![0; SAMPLES], vec![0; POOL]);
    let mut glyphs = Glyphs::new(&mut slots, &mut samples, &mut pool);
    glyphs.type_setter = Some(setter);
    // With a notice, the bar at the top alone.
    let height = if notice.is_some() { map.y(given[3] as i32) as u32 } else { height };
    let mut out = vec![0; (width * height * 3) as usize];
    let mut tile = vec![0; (TILE * TILE) as usize];
    for y in (0..height).step_by(TILE as usize) {
        for x in (0..width).step_by(TILE as usize) {
            let area = Area { x, y, width: TILE.min(width - x), height: TILE.min(height - y) };
            let pixels = &mut tile[..(area.width * area.height) as usize];
            let mut painter = Painter::new(pixels, map, area, &mut glyphs).expect("a tile");
            painter.clear(style.tokens().ground);
            painter.enter(0, 0, wide, high);
            painter.scenery(wide, high, &style.tokens().land);
            // As kernel/src/taskbar.rs draws them.
            if let &[status, taskbar, ..] = &given[3..] {
                painter.enter(0, 0, wide, status);
                painter.round(0, 0, wide, status, 0, style.glass());
                painter.fill(0, status as i32 - 1, wide, 1, style.tokens().line);
                if let Some(notice) = notice {
                    // As `paint_status` in kernel/src/terminal_window.rs.
                    let (ink, room) = (style.tokens().ink, status - 1);
                    let name = Letters { em: given[5], colour: ink, bold: true };
                    let mut left = 32 + painter.label((32, 0), room, 80, "WolfOS", name).expect("a font") as i32 + 14;
                    let chip = Letters { colour: style.on_accent(), bold: false, ..name };
                    let across = painter.label_width("Notice", given[5]).expect("a font") + 14;
                    painter.round(left, 6, across, room - 11, style.inner(), style.accent());
                    left += 15 + painter.label((left + 7, 0), room, wide / 2, "Notice", chip).expect("a font") as i32 + 7;
                    painter.label((left, 0), room, wide / 2, notice, Letters { bold: false, ..name });
                }
                painter.enter(0, (high - taskbar) as i32, wide, taskbar);
                painter.round(0, 0, wide, taskbar, 0, style.glass());
                painter.fill(0, 0, wide, 1, style.tokens().line);
            }
            for (row, line) in pixels.chunks(area.width as usize).enumerate() {
                let at = (((y + row as u32) * width + x) * 3) as usize;
                for (to, pixel) in out[at..].chunks_exact_mut(3).zip(line) {
                    to.copy_from_slice(&pixel.to_be_bytes()[1..]);
                }
            }
        }
    }
    std::io::stdout().write_all(&out).expect("someone reads it");
}
