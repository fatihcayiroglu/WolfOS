//! The EDIT control (ADR-0518): one line or many of plain text.

use alloc::{boxed::Box, string::String, vec, vec::Vec};

use crate::{Long, Word};
use crate::gdi;
use crate::message::{self, focused, send, vk};
use crate::raw::{get, maybe, put};
use crate::scroll;
use crate::window::{self, Paint, pair, state, unpair, wm, ws};
use crate::{menu, text, user};
use wolfos_winpe::draw::{Place, Point};

const MULTILINE: u32 = 4;
const UPPER: u32 = 8;
const LOWER: u32 = 0x10;
const PASSWORD: u32 = 0x20;
const AUTOHSCROLL: u32 = 0x80;
const NOHIDE: u32 = 0x100;
const READONLY: u32 = 0x800;
const WANTRETURN: u32 = 0x1000;
const NUMBER: u32 = 0x2000;

/// EN_*
const CHANGE: u32 = 0x300;
const UPDATE: u32 = 0x400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Line {
    from: usize,
    /// Without what ends it.
    to: usize,
}
struct Edit {
    /// With `\r\n` where lines end, as Windows keeps it.
    text: Vec<u16>,
    lines: Vec<Line>,
    /// Where the selection began, and where the caret is.
    anchor: usize,
    caret: usize,
    font: Word,
    height: i32,
    /// First line and first pixel seen.
    top: usize,
    left: i32,
    limit: usize,
    changed: bool,
    hidden: u16,
    margins: (i32, i32),
    tab: i32,
    /// What was there, and the caret, before the last change.
    undo: Option<(Vec<u16>, usize, usize)>,
    /// The last change was typing, which goes on in the same step.
    typing: bool,
    /// The column that going up and down keeps.
    wish: Option<i32>,
    place: Option<Place>,
}

fn with<R>(window: Word, f: impl FnOnce(&mut Edit) -> R) -> Option<R> {
    state::<Edit, R>(window, f)
}
fn told(window: Word, code: u32) {
    let id = window::with(window, |w| w.menu & 0xffff).unwrap_or(0);
    send(window::get_ancestor(window, 1), wm::COMMAND, id | Word::from(code) << 16, window as Long);
}
fn is_multi(window: Word) -> bool {
    window::style(window) & MULTILINE != 0
}
fn wraps(window: Word) -> bool {
    window::style(window) & (MULTILINE | AUTOHSCROLL) == MULTILINE && window::style(window) & ws::HSCROLL == 0
}

/// Ask how wide text is, with the control's font.
fn measured<R>(window: Word, f: impl FnOnce(&dyn Fn(&[u16]) -> i32) -> R) -> R {
    let dc = window::get_dc(window);
    let (font, tab, hidden) = with(window, |e| (e.font, e.tab, e.hidden)).unwrap_or((0, 32, 0));
    let secret = window::style(window) & PASSWORD != 0;
    if font != 0 {
        gdi::select_object(dc, font);
    }
    let answer = f(&|text| {
        if secret {
            return gdi::extent(dc, &vec![hidden; text.len()]).0;
        }
        // Tabs go to the next stop.
        let mut parts = text.split(|&u| u == 9);
        let first = parts.next().map_or(0, |p| if p.is_empty() { 0 } else { gdi::extent(dc, p).0 });
        parts.fold(first, |x, part| (x / tab + 1) * tab + if part.is_empty() { 0 } else { gdi::extent(dc, part).0 })
    });
    window::release_dc(window, dc);
    answer
}
/// The place text is in.
fn inner(window: Word) -> Place {
    let (width, height) = window::client_size(window);
    let edge = i32::from(window::style(window) & ws::BORDER != 0 && window::with(window, |w| w.ex & ws::EX_CLIENTEDGE == 0) == Some(true));
    with(window, |e| {
        e.place.unwrap_or(Place::new(1 + edge + e.margins.0, 1 + edge, width - 1 - edge - e.margins.1, height - 1 - edge))
    }).unwrap_or_default()
}
/// How many units the longest beginning of `text` has that is not wider.
fn fits(text: &[u16], wide: i32, measure: &dyn Fn(&[u16]) -> i32) -> usize {
    let (mut low, mut high) = (0, text.len());
    while low < high {
        let middle = (low + high).div_ceil(2);
        if measure(&text[..middle]) <= wide { low = middle } else { high = middle - 1 }
    }
    whole(text, low)
}
/// Not in the middle of a character of two units.
fn whole(text: &[u16], at: usize) -> usize {
    let inside = at > 0 && at < text.len() && (0xdc00..0xe000).contains(&text[at]) && (0xd800..0xdc00).contains(&text[at - 1]);
    let pair = at > 0 && at < text.len() && text[at] == 10 && text[at - 1] == 13;
    if inside || pair { at - 1 } else { at }
}
/// Where lines are, after the text changed.
fn lay_out(window: Word) {
    let wide = if wraps(window) { Some(inner(window).width().max(16)) } else { None };
    let multi = is_multi(window);
    let Some(text) = with(window, |e| core::mem::take(&mut e.text)) else { return };
    let mut lines = Vec::new();
    if !multi {
        lines.push(Line { from: 0, to: text.len() });
    } else {
        measured(window, |measure| {
            let mut from = 0;
            loop {
                let end = text[from..].iter().position(|&u| u == 10).map_or(text.len(), |n| from + n);
                let last = end == text.len();
                let shown = if !last && end > from && text[end - 1] == 13 { end - 1 } else { end };
                let mut at = from;
                if let Some(wide) = wide {
                    while measure(&text[at..shown]) > wide {
                        let count = fits(&text[at..shown], wide, measure).max(1);
                        // After the last space that fits.
                        let cut = text[at..at + count].iter().rposition(|&u| u == 32 || u == 9).map_or(count, |n| n + 1);
                        lines.push(Line { from: at, to: at + cut });
                        at += cut;
                    }
                }
                lines.push(Line { from: at, to: shown });
                if last {
                    break;
                }
                from = end + 1;
            }
        });
    }
    with(window, |e| {
        e.text = text;
        e.lines = lines;
        e.caret = e.caret.min(e.text.len());
        e.anchor = e.anchor.min(e.text.len());
        e.top = e.top.min(e.lines.len() - 1);
    });
    bars(window);
}
impl Edit {
    fn line_of(&self, at: usize) -> usize {
        self.lines.iter().rposition(|l| l.from <= at).unwrap_or(0)
    }
    fn selected(&self) -> (usize, usize) {
        (self.anchor.min(self.caret), self.anchor.max(self.caret))
    }
    fn part(&self, line: Line) -> Vec<u16> {
        self.text[line.from..line.to].to_vec()
    }
}
fn rows(window: Word) -> usize {
    let height = with(window, |e| e.height).unwrap_or(16).max(1);
    (inner(window).height() / height).max(1) as usize
}
/// The scroll bars show where the text is.
fn bars(window: Word) {
    let style = window::style(window);
    if style & (ws::VSCROLL | ws::HSCROLL) == 0 {
        return;
    }
    let page = rows(window) as i32;
    let Some((count, top, left)) = with(window, |e| (e.lines.len() as i32, e.top as i32, e.left)) else { return };
    if style & ws::VSCROLL != 0 {
        scroll::info(window, 1, [28, 15, 0, count - 1, page, top, 0].as_ptr(), true);
    }
    if style & ws::HSCROLL != 0 {
        let widest = {
            let lines = with(window, |e| {
                let mut lines = e.lines.clone();
                lines.sort_by_key(|l| l.from as Long - l.to as Long);
                lines.truncate(8);
                lines.into_iter().map(|l| e.part(l)).collect::<Vec<_>>()
            }).unwrap_or_default();
            measured(window, |measure| lines.iter().map(|l| measure(l)).max().unwrap_or(0))
        };
        scroll::info(window, 0, [28, 15, 0, widest + 20, inner(window).width(), left, 0].as_ptr(), true);
    }
}
fn indent(window: Word, line: &[u16], measure: &dyn Fn(&[u16]) -> i32) -> i32 {
    match window::style(window) & 3 {
        0 => 0,
        way => {
            let free = (inner(window).width() - measure(line)).max(0);
            if way == 1 { free / 2 } else { free }
        }
    }
}
/// Where a character is, in the client area.
fn point_of(window: Word, at: usize) -> Point {
    let place = inner(window);
    let Some((line, n, text, top, left, height)) = with(window, |e| {
        let n = e.line_of(at);
        let line = e.lines[n];
        (line, n, e.part(line), e.top, e.left, e.height)
    }) else { return (0, 0) };
    let x = measured(window, |measure| measure(&text[..at.min(line.to) - line.from]) + indent(window, &text, measure));
    (place.left + x - left, place.top + (n as i32 - top as i32) * height)
}
fn char_at(window: Word, (x, y): Point) -> usize {
    let place = inner(window);
    let Some((line, text, left)) = with(window, |e| {
        let n = (e.top as i32 + (y - place.top).div_euclid(e.height.max(1))).clamp(0, e.lines.len() as i32 - 1) as usize;
        let line = e.lines[n];
        (line, e.part(line), e.left)
    }) else { return 0 };
    let secret = window::style(window) & PASSWORD != 0;
    measured(window, |measure| {
        let x = x - place.left + left - indent(window, &text, measure);
        let mut n = fits(&text, x.max(0), measure);
        // The nearer side of the character that is there.
        if n < text.len() {
            let next = if secret { n + 1 } else { (n + 1..=text.len()).find(|&m| whole(&text, m) == m).unwrap_or(text.len()) };
            if x - measure(&text[..n]) > measure(&text[..next]) - x {
                n = next;
            }
        }
        line.from + n
    })
}
fn place_caret(window: Word) {
    if focused() != window {
        return;
    }
    let caret = with(window, |e| e.caret).unwrap_or(0);
    let (x, y) = point_of(window, caret);
    window::set_caret(x, y);
}
/// Scroll until the caret is seen.
fn follow(window: Word) {
    let place = inner(window);
    let page = rows(window);
    let caret = with(window, |e| e.caret).unwrap_or(0);
    let (x, _) = point_of(window, caret);
    let style = window::style(window);
    let moved = with(window, |e| {
        let before = (e.top, e.left);
        let line = e.line_of(e.caret);
        if style & MULTILINE != 0 {
            e.top = e.top.min(line).max((line + 1).saturating_sub(page));
        }
        if style & 3 == 0 && !(style & (MULTILINE | AUTOHSCROLL) == MULTILINE && style & ws::HSCROLL == 0) {
            let step = place.width() / 3;
            if x < place.left {
                e.left = (e.left - (place.left - x) - step).max(0);
            } else if x >= place.right {
                e.left += x - place.right + step.min(40) + 1;
            }
        }
        before != (e.top, e.left)
    });
    if moved == Some(true) {
        bars(window);
        redraw(window);
    }
    place_caret(window);
}
fn redraw(window: Word) {
    window::invalidate(window, None, true);
}
fn select(window: Word, anchor: usize, caret: usize) {
    let changed = with(window, |e| {
        let before = e.selected();
        let end = e.text.len();
        (e.anchor, e.caret) = (whole(&e.text, anchor.min(end)), whole(&e.text, caret.min(end)));
        e.typing = false;
        let now = e.selected();
        before != now && (before.0 != before.1 || now.0 != now.1)
    });
    if changed == Some(true) {
        redraw(window);
    }
    follow(window);
}
/// Put text where the selection is.
fn replace(window: Word, new: &[u16], undo: bool, typing: bool) -> bool {
    let style = window::style(window);
    let mut new: Vec<u16> = new.to_vec();
    if style & MULTILINE == 0 {
        let end = new.iter().position(|&u| u == 13 || u == 10).unwrap_or(new.len());
        new.truncate(end);
    }
    if style & (UPPER | LOWER) != 0 {
        let whole = String::from_utf16_lossy(&new);
        new = if style & UPPER != 0 { whole.to_uppercase() } else { whole.to_lowercase() }.encode_utf16().collect();
    }
    let full = with(window, |e| {
        let (from, to) = e.selected();
        let room = e.limit.saturating_sub(e.text.len() - (to - from));
        let full = new.len() > room;
        new.truncate(whole(&new, room.min(new.len())));
        if from == to && new.is_empty() {
            return full;
        }
        if !undo {
            e.undo = None;
        } else if !(typing && e.typing && e.undo.is_some()) {
            e.undo = Some((e.text.clone(), e.anchor, e.caret));
        }
        e.typing = typing;
        e.text.splice(from..to, new.iter().copied());
        e.caret = from + new.len();
        e.anchor = e.caret;
        e.changed = true;
        e.wish = None;
        full
    }).unwrap_or(false);
    lay_out(window);
    sync(window);
    if full {
        // EN_MAXTEXT
        told(window, 0x501);
    }
    told(window, UPDATE);
    redraw(window);
    follow(window);
    told(window, CHANGE);
    !full
}
/// What the window's text is elsewhere: for what tells about it.
fn sync(window: Word) {
    let text = with(window, |e| e.text.clone()).unwrap_or_default();
    window::with(window, |w| w.text = text);
}
fn set_text(window: Word, new: Vec<u16>) {
    with(window, |e| {
        e.text = new;
        (e.anchor, e.caret, e.top, e.left) = (0, 0, 0, 0);
        e.undo = None;
        e.changed = false;
    });
    lay_out(window);
    sync(window);
    if window::with(window, |w| w.seen()) == Some(true) {
        redraw(window);
        place_caret(window);
    }
}
fn copy(window: Word) -> bool {
    if window::style(window) & PASSWORD != 0 {
        return false;
    }
    let Some(part) = with(window, |e| {
        let (from, to) = e.selected();
        e.text[from..to].to_vec()
    }).filter(|p| !p.is_empty()) else { return false };
    user::set_clipboard_text(&part);
    true
}
fn undo(window: Word) -> bool {
    let done = with(window, |e| {
        let (text, anchor, caret) = e.undo.take()?;
        e.undo = Some((core::mem::replace(&mut e.text, text), e.anchor, e.caret));
        (e.anchor, e.caret, e.typing, e.changed) = (anchor, caret, false, true);
        Some(())
    }).flatten().is_some();
    if done {
        lay_out(window);
        sync(window);
        told(window, UPDATE);
        redraw(window);
        follow(window);
        told(window, CHANGE);
    }
    done
}
/// The beginning of the word before or after a place.
fn word(text: &[u16], mut at: usize, forward: bool) -> usize {
    let kind = |u: u16| match char::from_u32(u.into()) {
        Some(c) if c.is_whitespace() => 0,
        Some(c) if c.is_alphanumeric() || c == '_' => 1,
        None => 1,
        _ => 2,
    };
    if forward {
        let Some(&first) = text.get(at) else { return at };
        let first = kind(first);
        while at < text.len() && kind(text[at]) == first && first != 0 {
            at += 1;
        }
        while at < text.len() && kind(text[at]) == 0 {
            at += 1;
        }
    } else {
        while at > 0 && kind(text[at - 1]) == 0 {
            at -= 1;
        }
        if at > 0 {
            let first = kind(text[at - 1]);
            while at > 0 && kind(text[at - 1]) == first {
                at -= 1;
            }
        }
    }
    at
}
fn beside(text: &[u16], at: usize, forward: bool) -> usize {
    if forward {
        (at + 1..=text.len()).find(|&n| whole(text, n) == n).unwrap_or(text.len())
    } else {
        whole(text, at.saturating_sub(1))
    }
}
fn key(window: Word, key: u16) -> bool {
    let (shift, control) = (message::key_state(vk::SHIFT.into()) < 0, message::key_state(vk::CONTROL.into()) < 0);
    let style = window::style(window);
    let page = rows(window) as i32;
    let Some((text, anchor, caret, lines)) = with(window, |e| (e.text.clone(), e.anchor, e.caret, e.lines.clone())) else { return false };
    let n = lines.iter().rposition(|l| l.from <= caret).unwrap_or(0);
    let selected = anchor != caret;
    let vertical = |by: i32| {
        let to = (n as i32 + by).clamp(0, lines.len() as i32 - 1);
        let (x, y) = point_of(window, caret);
        let x = with(window, |e| *e.wish.get_or_insert(x)).unwrap_or(x);
        let height = with(window, |e| e.height).unwrap_or(16);
        let to = char_at(window, (x, y + (to - n as i32) * height + height / 2));
        (to, Some(x))
    };
    let multi = style & MULTILINE != 0;
    let (to, wish) = match key {
        vk::LEFT if selected && !shift => (anchor.min(caret), None),
        vk::RIGHT if selected && !shift => (anchor.max(caret), None),
        vk::LEFT => (if control { word(&text, caret, false) } else { beside(&text, caret, false) }, None),
        vk::RIGHT => (if control { word(&text, caret, true) } else { beside(&text, caret, true) }, None),
        vk::UP if multi => vertical(-1),
        vk::DOWN if multi => vertical(1),
        vk::UP => (beside(&text, caret, false), None),
        vk::DOWN => (beside(&text, caret, true), None),
        vk::PRIOR if multi => vertical(-page),
        vk::NEXT if multi => vertical(page),
        vk::HOME => (if control { 0 } else { lines[n].from }, None),
        vk::END => (if control { text.len() } else { lines[n].to }, None),
        vk::DELETE if style & READONLY == 0 => {
            if shift && selected {
                copy(window);
            } else if !selected {
                let end = if control { word(&text, caret, true) } else { beside(&text, caret, true) };
                with(window, |e| e.anchor = end);
            }
            replace(window, &[], true, false);
            return true;
        }
        vk::INSERT if control => {
            copy(window);
            return true;
        }
        vk::INSERT if shift => {
            send(window, wm::PASTE, 0, 0);
            return true;
        }
        _ => return false,
    };
    select(window, if shift { anchor } else { to }, to);
    with(window, |e| e.wish = wish);
    true
}
fn character(window: Word, unit: u16) {
    let style = window::style(window);
    let writable = style & READONLY == 0;
    match unit {
        1 => return select(window, 0, usize::MAX),
        3 => {
            copy(window);
            return;
        }
        _ if !writable => return,
        8 | 0x7f => {
            let Some((text, anchor, caret)) = with(window, |e| (e.text.clone(), e.anchor, e.caret)) else { return };
            if anchor == caret {
                let from = if unit == 8 { beside(&text, caret, false) } else { word(&text, caret, false) };
                if from == caret {
                    return;
                }
                with(window, |e| e.anchor = from);
            }
            replace(window, &[], true, true);
        }
        22 => {
            send(window, wm::PASTE, 0, 0);
        }
        24 => {
            send(window, wm::CUT, 0, 0);
        }
        26 => {
            undo(window);
        }
        13 | 10 => {
            if style & MULTILINE != 0 {
                replace(window, &[13, 10], true, true);
            }
        }
        9 => {
            if style & MULTILINE != 0 {
                replace(window, &[9], true, true);
            }
        }
        0..=31 => {}
        _ if style & NUMBER != 0 && !(0x30..=0x39).contains(&unit) => message::beep(),
        _ => {
            replace(window, &[unit], true, true);
        }
    }
}
fn paint(window: Word, given: Word) {
    let mut paint = Paint::default();
    let dc = if given != 0 { given } else { window::begin_paint(window, &mut paint) };
    let style = window::style(window);
    let gray = style & (READONLY | ws::DISABLED) != 0;
    let brush = send(window::get_ancestor(window, 1), if gray { wm::CTLCOLORSTATIC } else { wm::CTLCOLOREDIT }, dc, window as Long) as Word;
    let brush = if brush == 0 { gdi::system_brush(if gray { 15 } else { 5 }) } else { brush };
    let (width, height) = window::client_size(window);
    let all = Place::new(0, 0, width, height);
    gdi::fill(dc, all, brush);
    if style & ws::BORDER != 0 && window::with(window, |w| w.ex & ws::EX_CLIENTEDGE == 0) == Some(true) {
        user::frame_rect(dc, &all, gdi::system_brush(6));
    }
    let place = inner(window);
    let Some((font, line_height, top, left, lines, selected, hidden, tab)) =
        with(window, |e| (e.font, e.height, e.top, e.left, e.lines.clone(), e.selected(), e.hidden, e.tab))
    else {
        return;
    };
    if font != 0 {
        gdi::select_object(dc, font);
    }
    if style & ws::DISABLED != 0 {
        gdi::set_text_colour(dc, gdi::system(17));
    }
    let show = focused() == window || style & NOHIDE != 0;
    gdi::save_dc(dc);
    gdi::clip_to(dc, place.left, place.top, place.right, place.bottom);
    gdi::set_back_mode(dc, 1);
    for (n, line) in lines.iter().enumerate().skip(top) {
        let y = place.top + (n - top) as i32 * line_height;
        if y >= place.bottom {
            break;
        }
        let text = with(window, |e| e.part(*line)).unwrap_or_default();
        let secret = style & PASSWORD != 0;
        let x0 = place.left - left + measured(window, |measure| indent(window, &text, measure));
        let wide = |upto: usize| measured(window, |measure| measure(&text[..upto]));
        // Before, in and after the selection.
        let (a, b) = (selected.0.clamp(line.from, line.to) - line.from, selected.1.clamp(line.from, line.to) - line.from);
        let (a, b) = if show { (a, b) } else { (0, 0) };
        for (from, to, on) in [(0, a, false), (a, b, true), (b, text.len(), false)] {
            if from == to {
                continue;
            }
            let (x1, x2) = (x0 + wide(from), x0 + wide(to));
            let old = on.then(|| {
                gdi::fill(dc, Place::new(x1, y, x2, y + line_height), gdi::system_brush(13));
                gdi::set_text_colour(dc, gdi::system(14))
            });
            if secret {
                gdi::write_text(dc, x1, y, &vec![hidden; to - from]);
            } else {
                let mut x = x1 - x0;
                for (n, part) in text[from..to].split(|&u| u == 9).enumerate() {
                    if n != 0 {
                        x = (x / tab + 1) * tab;
                    }
                    if !part.is_empty() {
                        gdi::write_text(dc, x0 + x, y, part);
                        x += gdi::extent(dc, part).0;
                    }
                }
            }
            if let Some(old) = old {
                gdi::set_text_colour(dc, old);
            }
        }
    }
    gdi::restore_dc(dc, -1);
    if given == 0 {
        window::end_paint(window, &paint);
    }
}
fn follow_pointer(window: Word) {
    let anchor = with(window, |e| e.anchor).unwrap_or(0);
    message::set_capture(window);
    message::modal(|m| {
        if message::captured() != window || m.what == wm::LBUTTONUP {
            return false;
        }
        if m.what == wm::MOUSEMOVE {
            let at = window::screen_to_client(window, m.at);
            select(window, anchor, char_at(window, at));
        }
        true
    });
    if message::captured() == window {
        message::release_capture();
    }
}
fn new_font(window: Word, font: Word) {
    with(window, |e| e.font = font);
    let dc = window::get_dc(window);
    if font != 0 {
        gdi::select_object(dc, font);
    }
    let height = gdi::extent(dc, &[0x78]).1.max(1);
    let average = gdi::metrics(dc).map_or(8, |m| m.0[5]);
    window::release_dc(window, dc);
    with(window, |e| {
        e.height = height;
        e.tab = (average * 8).max(1);
    });
    lay_out(window);
}
fn popup(window: Word, at: Point) {
    let style = window::style(window);
    let Some((selected, any, undoes)) = with(window, |e| (e.anchor != e.caret, !e.text.is_empty(), e.undo.is_some())) else { return };
    let writable = style & READONLY == 0;
    let copies = selected && style & PASSWORD == 0;
    let lines = [
        ("Undo", wm::UNDO, writable && undoes),
        ("", 0, false),
        ("Cut", wm::CUT, copies && writable),
        ("Copy", wm::COPY, copies),
        ("Paste", wm::PASTE, writable && user::has_clipboard_text()),
        ("Delete", wm::CLEAR, selected && writable),
        ("", 0, false),
        ("Select All", 0xb1, any),
    ];
    match menu::quick(window, at, &lines) {
        0 => {}
        0xb1 => select(window, 0, usize::MAX),
        what => {
            send(window, what, 0, 0);
        }
    }
}

pub extern "win64" fn proc(window: Word, what: u32, w: Word, l: Long) -> Long {
    match what {
        wm::NCCREATE => {
            let edit = Edit {
                text: Vec::new(),
                lines: vec![Line { from: 0, to: 0 }],
                anchor: 0,
                caret: 0,
                font: 0,
                height: 16,
                top: 0,
                left: 0,
                limit: 0x7fff_fffe,
                changed: false,
                hidden: 0x25cf,
                margins: (1, 1),
                tab: 64,
                undo: None,
                typing: false,
                wish: None,
                place: None,
            };
            window::with(window, |w| w.state = Some(Box::new(edit)));
        }
        wm::CREATE => {
            new_font(window, 0);
            let text = window::with(window, |w| w.text.clone()).unwrap_or_default();
            set_text(window, text);
            return 0;
        }
        wm::SETTEXT => {
            set_text(window, text::units(l as *const u16));
            told(window, UPDATE);
            told(window, CHANGE);
            return 1;
        }
        wm::GETTEXT => return with(window, |e| message::give_text(&e.text, l as *mut u16, w as usize)).unwrap_or(0) as Long,
        wm::GETTEXTLENGTH => return with(window, |e| e.text.len()).unwrap_or(0) as Long,
        wm::SETFONT => {
            new_font(window, w);
            redraw(window);
            if focused() == window {
                let height = with(window, |e| e.height).unwrap_or(16);
                window::create_caret(window, 0, 1, height);
                window::show_caret(window);
                place_caret(window);
            }
            return 0;
        }
        wm::GETFONT => return with(window, |e| e.font).unwrap_or(0) as Long,
        wm::SIZE => {
            lay_out(window);
            redraw(window);
            place_caret(window);
            return 0;
        }
        wm::ERASEBKGND => return 1,
        wm::PAINT => {
            paint(window, w);
            return 0;
        }
        wm::PRINTCLIENT => {
            paint(window, w);
            return 0;
        }
        wm::ENABLE => redraw(window),
        wm::SETFOCUS => {
            let height = with(window, |e| e.height).unwrap_or(16);
            window::create_caret(window, 0, 1, height);
            window::show_caret(window);
            place_caret(window);
            if with(window, |e| e.anchor != e.caret) == Some(true) {
                redraw(window);
            }
            told(window, 0x100);
            return 0;
        }
        wm::KILLFOCUS => {
            window::destroy_caret();
            if with(window, |e| e.anchor != e.caret) == Some(true) {
                redraw(window);
            }
            told(window, 0x200);
            return 0;
        }
        wm::LBUTTONDOWN => {
            let at = char_at(window, unpair(l));
            // MK_SHIFT
            let anchor = if w & 4 != 0 { with(window, |e| e.anchor).unwrap_or(at) } else { at };
            if focused() != window {
                message::focus(window);
            }
            select(window, anchor, at);
            with(window, |e| e.wish = None);
            follow_pointer(window);
            return 0;
        }
        wm::LBUTTONDBLCLK => {
            let at = char_at(window, unpair(l));
            let text = with(window, |e| e.text.clone()).unwrap_or_default();
            let to = word(&text, at, true);
            select(window, word(&text, to.max(1).min(text.len()), false).min(at), to);
            return 0;
        }
        wm::RBUTTONDOWN => {
            message::focus(window);
            return 0;
        }
        wm::CONTEXTMENU => {
            let at = if l as i32 == -1 { window::client_to_screen(window, (4, 4)) } else { unpair(l) };
            popup(window, at);
            return 0;
        }
        wm::KEYDOWN => {
            if crate::control::field_key(window, w) || key(window, w as u16) {
                return 0;
            }
        }
        wm::CHAR => {
            character(window, w as u16);
            return 0;
        }
        wm::GETDLGCODE => {
            let style = window::style(window);
            let mut code = 0x80 | 1 | 8;
            if style & MULTILINE != 0 {
                code |= 2 | if l != 0 && style & WANTRETURN != 0 { let m = get(l as *const message::Message); if m.what == wm::KEYDOWN && m.w == 13 { 4 } else { 0 } } else { 0 };
                code &= !2;
            }
            if l != 0 && crate::control::field_open(window) {
                let m = get(l as *const message::Message);
                code |= if m.what == wm::KEYDOWN && matches!(m.w, 13 | 27) { 4 } else { 0 };
            }
            return code;
        }
        wm::MOUSEWHEEL if is_multi(window) => {
            send(window, 0xb6, 0, scroll::wheel(w).into());
            return 0;
        }
        wm::VSCROLL => {
            let page = rows(window) as Long;
            let by = match w & 0xffff {
                0 => -1,
                1 => 1,
                2 => -page,
                3 => page,
                4 | 5 => {
                    let mut info = [28, 0x17, 0, 0, 0, 0, 0];
                    scroll::get_info(window, 1, info.as_mut_ptr());
                    Long::from(info[6]) - with(window, |e| e.top).unwrap_or(0) as Long
                }
                6 => Long::from(i32::MIN),
                7 => Long::from(i32::MAX),
                _ => return 0,
            };
            send(window, 0xb6, 0, by);
            return 0;
        }
        wm::HSCROLL => {
            let page = inner(window).width();
            let mut info = [28, 0x17, 0, 0, 0, 0, 0];
            scroll::get_info(window, 0, info.as_mut_ptr());
            let most = (info[3] - info[4] + 1).max(0);
            with(window, |e| {
                e.left = match w & 0xffff {
                    0 => e.left - 16,
                    1 => e.left + 16,
                    2 => e.left - page,
                    3 => e.left + page,
                    4 | 5 => info[6],
                    6 => 0,
                    7 => most,
                    _ => e.left,
                }.clamp(0, most);
            });
            bars(window);
            redraw(window);
            place_caret(window);
            return 0;
        }
        wm::CUT => {
            if window::style(window) & READONLY == 0 && copy(window) {
                replace(window, &[], true, false);
            }
            return 0;
        }
        wm::COPY => return copy(window).into(),
        wm::PASTE => {
            if window::style(window) & READONLY == 0
                && let Some(text) = user::clipboard_text()
            {
                replace(window, &text, true, false);
            }
            return 0;
        }
        wm::CLEAR => {
            if window::style(window) & READONLY == 0 {
                replace(window, &[], true, false);
            }
            return 0;
        }
        wm::UNDO | 0xc7 => return undo(window).into(),
        _ => {}
    }
    // EM_*
    let edit = |f: &mut dyn FnMut(&mut Edit) -> Long| with(window, |e| f(e)).unwrap_or(0);
    match what {
        // GETSEL
        0xb0 => {
            let (from, to) = with(window, |e| e.selected()).unwrap_or((0, 0));
            maybe(w as *mut u32, from as u32);
            maybe(l as *mut u32, to as u32);
            pair(from.min(0xffff) as i32, to.min(0xffff) as i32)
        }
        // SETSEL
        0xb1 => {
            if w as i32 == -1 {
                let caret = with(window, |e| e.caret).unwrap_or(0);
                select(window, caret, caret);
            } else {
                select(window, w as u32 as usize, if (l as i32) < 0 { usize::MAX } else { l as usize });
            }
            0
        }
        // GETRECT, SETRECT
        0xb2 => {
            put(l as *mut Place, inner(window));
            0
        }
        0xb3 | 0xb4 => {
            let place = (l != 0).then(|| get(l as *const Place));
            edit(&mut |e| {
                e.place = place;
                0
            });
            lay_out(window);
            redraw(window);
            0
        }
        // SCROLL, LINESCROLL
        0xb5 => {
            send(window, wm::VSCROLL, w, 0);
            0
        }
        0xb6 => {
            if !is_multi(window) {
                return 0;
            }
            let last = with(window, |e| e.lines.len()).unwrap_or(1).saturating_sub(rows(window));
            edit(&mut |e| {
                e.top = (e.top as Long + l).clamp(0, last as Long) as usize;
                0
            });
            bars(window);
            redraw(window);
            place_caret(window);
            1
        }
        // SCROLLCARET
        0xb7 => {
            follow(window);
            1
        }
        0xb8 => edit(&mut |e| e.changed.into()),
        0xb9 => edit(&mut |e| {
            e.changed = w != 0;
            0
        }),
        // GETLINECOUNT, LINEINDEX, LINELENGTH, LINEFROMCHAR, GETLINE
        0xba => edit(&mut |e| e.lines.len() as Long),
        0xbb => edit(&mut |e| {
            let n = if w as i32 == -1 { e.line_of(e.caret) } else { w as usize };
            e.lines.get(n).map_or(-1, |l| l.from as Long)
        }),
        0xc1 => edit(&mut |e| {
            let at = if w as i32 == -1 { e.caret } else { w as usize };
            let line = e.lines[e.line_of(at)];
            (line.to - line.from) as Long
        }),
        0xc9 => edit(&mut |e| e.line_of(if w as i32 == -1 { e.caret } else { w as usize }) as Long),
        0xc4 => {
            let room = usize::from(get(l as *const u16));
            let Some(line) = with(window, |e| e.lines.get(w as usize).map(|&l| e.part(l))).flatten() else { return 0 };
            let count = line.len().min(room);
            line[..count].iter().enumerate().for_each(|(n, &u)| put((l as *mut u16).wrapping_add(n), u));
            count as Long
        }
        // REPLACESEL
        0xc2 => {
            replace(window, &text::units(l as *const u16), w != 0, false);
            0
        }
        // LIMITTEXT
        0xc5 => edit(&mut |e| {
            e.limit = if w == 0 { 0x7fff_fffe } else { w as usize };
            0
        }),
        0xd5 => edit(&mut |e| e.limit as Long),
        // CANUNDO, EMPTYUNDOBUFFER
        0xc6 => edit(&mut |e| e.undo.is_some().into()),
        0xcd => edit(&mut |e| {
            e.undo = None;
            0
        }),
        // SETTABSTOPS: only one distance for all.
        0xcb => {
            let dc = window::get_dc(window);
            let average = gdi::metrics(dc).map_or(8, |m| m.0[5]);
            window::release_dc(window, dc);
            let units = if w == 0 { 32 } else { get(l as *const i32) };
            edit(&mut |e| {
                e.tab = (units * average / 4).max(1);
                0
            });
            redraw(window);
            (w <= 1).into()
        }
        // SETPASSWORDCHAR
        0xcc => {
            window::with(window, |v| v.style = if w != 0 { v.style | PASSWORD } else { v.style & !PASSWORD });
            edit(&mut |e| {
                e.hidden = if w == Word::from(b'*') { 0x25cf } else { w as u16 };
                0
            });
            redraw(window);
            0
        }
        0xd2 => if window::style(window) & PASSWORD != 0 { edit(&mut |e| e.hidden.into()) } else { 0 },
        0xce => edit(&mut |e| e.top as Long),
        // SETREADONLY
        0xcf => {
            window::with(window, |v| v.style = if w != 0 { v.style | READONLY } else { v.style & !READONLY });
            redraw(window);
            1
        }
        // SETMARGINS, GETMARGINS
        0xd3 => {
            edit(&mut |e| {
                if w & 1 != 0 {
                    e.margins.0 = i32::from(l as u16);
                }
                if w & 2 != 0 {
                    e.margins.1 = i32::from((l >> 16) as u16);
                }
                0
            });
            lay_out(window);
            redraw(window);
            0
        }
        0xd4 => edit(&mut |e| pair(e.margins.0, e.margins.1)),
        0xd6 => {
            let (x, y) = point_of(window, w as usize);
            pair(x, y)
        }
        0xd7 => {
            let at = char_at(window, unpair(l));
            pair(at as i32, with(window, |e| e.line_of(at)).unwrap_or(0) as i32)
        }
        _ => window::default_w(window, what, w, l),
    }
}
