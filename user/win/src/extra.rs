//! The many small things larger programs ask for besides: PuTTY, SDL2's games,
//! 7-Zip's windows, Notepad++ and SumatraPDF (ADR-0573).

use alloc::{string::String, vec::Vec};

use crate::{Unread, WORD, Word, either};
use crate::com::{self, INVALID};
use crate::files::{self, error::*};
use crate::io::answer;
use crate::raw::{bytes, get, give, maybe, put, room};
use crate::text::{self, give_narrow, give_wide, maybe_wide, narrow, wide};
use crate::thread::set_error;
use crate::{gdi, ole, registry, shell, window};
use wolfos_winpe::draw::Place;

/// E_NOTIMPL, E_FAIL
const NOT_MADE: u32 = 0x8000_4001;
const FAIL: u32 = 0x8000_4005;

pub extern "win64" fn not_made<const N: usize>(_: Unread<N>) -> u32 {
    NOT_MADE
}
/// 0 or null, and that there is no such thing here.
pub extern "win64" fn not_here<const N: usize>(_: Unread<N>) -> Word {
    set_error(NOT_SUPPORTED);
    0
}
pub extern "win64" fn denied<const N: usize>(_: Unread<N>) -> u32 {
    answer(Err(ACCESS_DENIED))
}
/// STATUS_ACCESS_DENIED: what the machine's people may do is not a program's.
pub extern "win64" fn policy_denied<const N: usize>(_: Unread<N>) -> u32 {
    0xc000_0022
}
/// 0: it is taken, and there is nobody to tell.
pub extern "win64" fn unheard<const N: usize>(_: Unread<N>) -> u32 {
    0
}
pub extern "win64" fn no_change<const N: usize>(_: Unread<N>) {}
pub extern "win64" fn is_so<const N: usize>(_: Unread<N>) -> u32 {
    1
}

// KERNEL32.

pub extern "win64" fn compressed_size_w(path: *const u16, high: *mut u32) -> u32 {
    match files::info(&files::full(&wide(path))) {
        Ok(info) => {
            set_error(0);
            maybe(high, (info.size >> 32) as u32);
            info.size as u32
        }
        Err(why) => {
            set_error(why);
            u32::MAX
        }
    }
}
/// `ReplaceFile`: the new one is under the old one's name, which may go on
/// under another.
pub extern "win64" fn replace_w(old: *const u16, new: *const u16, backup: *const u16, _flags: u32, _zero: Word, _nothing: Word) -> u32 {
    let (old, new) = (files::full(&wide(old)), files::full(&wide(new)));
    answer((|| {
        files::info(&old)?;
        files::info(&new)?;
        if let Some(backup) = maybe_wide(backup) {
            files::rename(&old, &files::full(&backup), true)?;
        }
        files::rename(&new, &old, true)
    })())
}
pub extern "win64" fn computer_name_a(to: *mut u8, count: *mut u32) -> u32 {
    let most = get(count);
    if give_narrow("WOLFOS", to, most as usize) >= most {
        put(count, 7);
        return answer(Err(111));
    }
    put(count, 6);
    1
}
/// All programs have the same turn, NORMAL_PRIORITY_CLASS: any of the classes
/// is accepted as the wish it is.
pub extern "win64" fn set_class(_process: Word, class: u32) -> u32 {
    answer(if matches!(class, 0x20 | 0x40 | 0x80 | 0x100 | 0x4000 | 0x8000 | 0x10_0000 | 0x20_0000) { Ok(()) } else { Err(INVALID_PARAMETER) })
}
pub extern "win64" fn class(_process: Word) -> u32 {
    0x20
}
/// `GetThreadGroupAffinity`: the processors, all in the first group.
pub extern "win64" fn group_affinity(_thread: Word, to: *mut Word) -> u32 {
    put(to, wolfos::affinity() as Word);
    put(to.wrapping_add(1), 0);
    if either(true, false) { 1 } else { (put(to.wrapping_add(2), 0), 1).1 }
}
pub extern "win64" fn stop_here() {
    // SAFETY: how `fault` says that it is called.
    let raise: extern "win64" fn(u32, u32, u32, Word) = unsafe { core::mem::transmute(crate::fault::win_raise as *const ()) };
    raise(0x8000_0003, 0, 0, 0);
}
/// `EnumResourceLanguages`: a resource is there in the one language it has.
pub extern "win64" fn resource_languages(module: Word, kind: Word, name: Word, call: Word, with: Word) -> u32 {
    // SAFETY: the program said that this is a function of this kind.
    let call: extern "win64" fn(Word, Word, Word, u16, Word) -> u32 = unsafe { core::mem::transmute(call) };
    call(module, kind, name, 0x409, with)
}
/// `SetThreadUILanguage`: the one there is.
pub extern "win64" fn same_language(_language: u16) -> u16 {
    0x409
}
pub extern "win64" fn languages_a(call: Word, _flags: u32) -> u32 {
    // SAFETY: as above.
    let call: extern "win64" fn(*const u8) -> u32 = unsafe { core::mem::transmute(call) };
    call(c"00000409".as_ptr().cast());
    1
}
pub extern "win64" fn string_type_ex_w(_language: u32, kind: u32, from: *const u16, count: i32, to: *mut u16) -> u32 {
    text::string_type(kind, from, count, to)
}
fn widened(from: *const u8, count: i32) -> Vec<u16> {
    let text = if count < 0 { [&text::bytes(from)[..], &[0]].concat() } else { Vec::from(bytes(from, count as usize)) };
    String::from_utf8_lossy(&text).encode_utf16().collect()
}
pub extern "win64" fn string_type_ex_a(_language: u32, kind: u32, from: *const u8, count: i32, to: *mut u16) -> u32 {
    let units = widened(from, count);
    text::string_type(kind, units.as_ptr(), units.len() as i32, to)
}
pub extern "win64" fn map_a(_language: u32, flags: u32, from: *const u8, count: i32, to: *mut u8, most: i32) -> i32 {
    let units = widened(from, count);
    let mut mapped = alloc::vec![0u16; units.len() * 3 + 1];
    let done = text::map(flags, units.as_ptr(), units.len() as i32, mapped.as_mut_ptr(), mapped.len() as i32);
    let text = String::from_utf16_lossy(&mapped[..done.max(0) as usize]);
    if most == 0 {
        return text.len() as i32;
    }
    if (most as usize) < text.len() {
        set_error(INSUFFICIENT_BUFFER);
        return 0;
    }
    room(to, text.len()).copy_from_slice(text.as_bytes());
    text.len() as i32
}
/// `FoldString`: only digits of other scripts as 0 to 9 (MAP_FOLDDIGITS).
pub extern "win64" fn fold_w(flags: u32, from: *const u16, count: i32, to: *mut u16, most: i32) -> i32 {
    if flags != 0x80 {
        // ERROR_INVALID_FLAGS
        set_error(1004);
        return 0;
    }
    let units: Vec<u16> = if count < 0 { text::units(from).into_iter().chain([0]).collect() } else { (0..count as usize).map(|n| get(from.wrapping_add(n))).collect() };
    if most == 0 {
        return units.len() as i32;
    }
    if (most as usize) < units.len() {
        set_error(INSUFFICIENT_BUFFER);
        return 0;
    }
    // Where the digits of a script begin with its zero.
    const ZEROS: [u16; 13] = [0x660, 0x6f0, 0x7c0, 0x966, 0x9e6, 0xa66, 0xae6, 0xb66, 0xbe6, 0xc66, 0xe50, 0xed0, 0xff10];
    for (n, unit) in units.iter().enumerate() {
        let digit = ZEROS.iter().find(|&&zero| (zero..zero + 10).contains(unit)).map(|zero| unit - zero + 0x30);
        put(to.wrapping_add(n), digit.unwrap_or(*unit));
    }
    units.len() as i32
}

// USER32.

pub extern "win64" fn last_popup(window: Word) -> Word {
    window
}
/// WINDOWINFO
pub extern "win64" fn window_info(window: Word, to: *mut u32) -> u32 {
    if window::is_window(window) == 0 {
        return answer(Err(1400));
    }
    let (mut whole, mut inner) = (Place::default(), Place::default());
    window::get_window_rect(window, &mut whole);
    window::get_client_rect(window, &mut inner);
    let mut corner = (0, 0);
    window::client_to_screen_call(window, &mut corner);
    inner = Place::sized(corner.0, corner.1, inner.width(), inner.height());
    let (style, ex) = window::with(window, |w| (w.style, w.ex)).unwrap_or_default();
    put(to.wrapping_add(1).cast(), [whole, inner]);
    let edge = (inner.left - whole.left) as u32;
    let is_active = u32::from(crate::message::active() == window);
    put(to.wrapping_add(9).cast(), [style, ex, is_active, edge, edge, 0xc000 | 0x0500 << 16]);
    1
}
/// WolfOS lets no program press keys for the person.
pub extern "win64" fn press<const N: usize>(_: Unread<N>) -> u32 {
    set_error(ACCESS_DENIED);
    0
}
pub extern "win64" fn letters_ex(key: u32, scan: u32, state: *const u8, to: *mut u8, flags: u32, _layout: Word) -> i32 {
    let mut units = [0u16; 2];
    let count = crate::user::to_letters(key, scan, state, units.as_mut_ptr(), 2, flags).clamp(0, 2) as usize;
    let text = String::from_utf16_lossy(&units[..count]);
    // There is room for two bytes.
    if text.len() > 2 {
        return 0;
    }
    room(to, text.len()).copy_from_slice(text.as_bytes());
    text.len() as i32
}
pub extern "win64" fn letters(key: u32, scan: u32, state: *const u8, to: *mut u8, flags: u32) -> i32 {
    letters_ex(key, scan, state, to, flags, 0)
}
/// The console's letters are the same as the others: UTF-8.
pub extern "win64" fn same_letters(from: *const u8, to: *mut u8) -> u32 {
    let text = text::bytes(from);
    give(to, &text);
    1
}
pub extern "win64" fn same_letters_counted(from: *const u8, to: *mut u8, count: u32) -> u32 {
    let text = Vec::from(bytes(from, count as usize));
    room(to, text.len()).copy_from_slice(&text);
    1
}
pub extern "win64" fn letters_counted_w(from: *const u16, to: *mut u8, count: u32) -> u32 {
    let units: Vec<u16> = (0..count as usize).map(|n| get(from.wrapping_add(n))).collect();
    let text = String::from_utf16_lossy(&units);
    // One byte for each unit, says the function, so what does not fit is cut.
    let mut end = text.len().min(count as usize);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    room(to, end).copy_from_slice(&text.as_bytes()[..end]);
    1
}
/// DDE: DMLERR_SYS_ERROR, nobody talks like that any more.
pub extern "win64" fn no_talk(_to: Word, _call: Word, _what: u32, _zero: u32) -> u32 {
    0x400f
}
pub extern "win64" fn same_parameter(l: Word, _in: u32, _out: u32, _low: Word, _high: Word) -> Word {
    l
}

// GDI32.

/// Only what is so already: GM_COMPATIBLE.
pub extern "win64" fn set_graphics(_dc: Word, mode: i32) -> i32 {
    if mode == 1 { 1 } else { 0 }
}
/// GDI_ERROR: nothing is drawn from right to left.
pub extern "win64" fn set_layout(_dc: Word, layout: u32) -> u32 {
    if layout == 0 { 0 } else { u32::MAX }
}
pub extern "win64" fn abc_widths_float(dc: Word, first: u32, last: u32, to: *mut [f32; 3]) -> u32 {
    for ch in first..=last {
        let mut widths = [0; 3];
        if gdi::abc_widths_w(dc, ch, ch, &mut widths) == 0 {
            return 0;
        }
        put(to.wrapping_add((ch - first) as usize), widths.map(|w: i32| w as f32));
    }
    1
}

/// CHOOSEFONTA: LOGFONTA has the same fields but for the name.
pub extern "win64" fn font_a(at: *mut u8) -> u32 {
    let place = at.wrapping_add(either(24, 12)).cast::<*mut u8>();
    let to = get(place);
    if to.is_null() {
        return crate::ask::font_w(at);
    }
    let mut font: gdi::Font = Default::default();
    let head = 28;
    room((&raw mut font).cast(), head).copy_from_slice(bytes(to, head));
    give_wide(&narrow(to.wrapping_add(head)), font.face.as_mut_ptr(), 32);
    put(place, (&raw mut font).cast());
    let done = crate::ask::font_w(at);
    put(place, to);
    if done != 0 {
        room(to, head).copy_from_slice(bytes((&raw const font).cast(), head));
        give_narrow(&text::wide(font.face.as_ptr()), to.wrapping_add(head), 32);
    }
    done
}

// ADVAPI32.

pub extern "win64" fn each_key_old_a(key: Word, n: u32, to: *mut u8, count: u32) -> u32 {
    let mut count = count;
    registry::each_key_a(key, n, to, &mut count, 0, 0, 0, core::ptr::null_mut())
}
/// ERROR_NONE_MAPPED
pub extern "win64" fn no_account<const N: usize>(_: Unread<N>) -> u32 {
    answer(Err(1332))
}
pub extern "win64" fn no_right<const N: usize>(_: Unread<N>) -> u32 {
    ACCESS_DENIED
}
pub extern "win64" fn no_entry<const N: usize>(_: Unread<N>) -> u32 {
    FILE_NOT_FOUND
}

// SHELL32, SHLWAPI and OLE32.

/// FOLDERID_*, by CSIDL_*.
static KNOWN: [(u128, u32); 14] = [
    (com::guid(0x3eb6_85db, 0x65f9, 0x4cf6, 0xa03a_e3ef_6572_9f3d), 0x1a),
    (com::guid(0xf1b3_2785, 0x6fba, 0x4fcf, 0x9d55_7b8e_7f15_7091), 0x1c),
    (com::guid(0xfdd3_9ad0, 0x238f, 0x46af, 0xadb4_6c85_4803_69c7), 0x05),
    (com::guid(0xb4bf_cc3a, 0xdb2c, 0x424c, 0xb029_7fe9_9a87_c641), 0x10),
    (com::guid(0x5e6c_858f, 0x0e22, 0x4760, 0x9afe_ea33_17b6_7173), 0x28),
    (com::guid(0x62ab_5d82, 0xfdc1, 0x4dc3, 0xa9dd_070d_1d49_5d97), 0x23),
    (com::guid(0x905e_63b6, 0xc1bf, 0x494e, 0xb29c_65b7_32d3_d21a), 0x26),
    (com::guid(0x6d80_9377, 0x6af0, 0x444b, 0x8957_a377_3f02_200e), 0x26),
    (com::guid(0x4bd8_d571, 0x6d19, 0x48d3, 0xbe97_4222_2008_0e43), 0x0d),
    (com::guid(0x33e2_8130, 0x4e1e, 0x4676, 0x835a_9839_5c3b_c3bb), 0x27),
    (com::guid(0x1898_9b1d, 0x99b5, 0x455b, 0x841c_ab7c_74e4_ddfc), 0x0e),
    (com::guid(0xf38b_f404, 0x1d43, 0x42f2, 0x9305_67de_0b28_fc23), 0x24),
    (com::guid(0x1ac1_4e77, 0x02e7, 0x4e5d, 0xb744_2eb1_ae51_98b7), 0x25),
    (com::guid(0xa77f_5d77, 0x2e2b, 0x44c3, 0xa6a2_aba6_0105_4a51), 0x02),
];
pub extern "win64" fn known_folder(which: *const u128, _flags: u32, _token: Word, to: *mut Word) -> u32 {
    put(to, 0);
    let which = get(which);
    let Some(path) = KNOWN.iter().find(|known| known.0 == which).and_then(|known| shell::there(known.1)) else {
        // ERROR_FILE_NOT_FOUND as COM says it
        return 0x8007_0002;
    };
    let units: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let at = ole::take(units.len() as Word * 2);
    if at == 0 {
        return 0x8007_000e;
    }
    room(at as *mut u8, units.len() * 2).copy_from_slice(bytes(units.as_ptr().cast(), units.len() * 2));
    put(to, at);
    0
}
/// `SHCreateItemFromParsingName` and others, whose last is for the object.
pub extern "win64" fn no_item(_name: Word, _with: Word, _kind: Word, to: *mut Word) -> u32 {
    maybe(to, 0);
    NOT_MADE
}
/// HRESULT_FROM_WIN32(ERROR_NO_ASSOCIATION)
pub extern "win64" fn no_program<const N: usize>(_: Unread<N>) -> u32 {
    0x8007_0483
}

/// Hue, lightness and saturation, from 0 to 240.
fn to_hls(colour: u32) -> [i32; 3] {
    let [r, g, b] = [colour, colour >> 8, colour >> 16].map(|c| (c & 0xff) as i32);
    let (most, least) = (r.max(g).max(b), r.min(g).min(b));
    let (sum, span) = (most + least, most - least);
    let light = (sum * 240 + 255) / 510;
    if span == 0 {
        // 160 is what Windows has for a hue that is none.
        return [160, light, 0];
    }
    let over = if light <= 120 { sum } else { 510 - sum };
    let rich = (span * 240 + over / 2) / over;
    let away = |c: i32| ((most - c) * 40 + span / 2) / span;
    let hue = if r == most { away(b) - away(g) } else if g == most { 80 + away(r) - away(b) } else { 160 + away(g) - away(r) };
    [hue.rem_euclid(240), light, rich]
}
fn from_hls([hue, light, rich]: [i32; 3]) -> u32 {
    if rich == 0 {
        return (light * 255 / 240) as u32 * 0x1_0101;
    }
    let high = if light <= 120 { (light * (240 + rich) + 120) / 240 } else { light + rich - (light * rich + 120) / 240 };
    let low = 2 * light - high;
    let part = |hue: i32| {
        let value = match hue.rem_euclid(240) {
            h @ 0..40 => low + ((high - low) * h + 20) / 40,
            40..120 => high,
            h @ 120..160 => low + ((high - low) * (160 - h) + 20) / 40,
            _ => low,
        };
        ((value * 255 + 120) / 240).clamp(0, 255) as u32
    };
    part(hue + 80) | part(hue) << 8 | part(hue - 80) << 16
}
pub extern "win64" fn to_hls_call(colour: u32, hue: *mut u16, light: *mut u16, rich: *mut u16) {
    for (to, value) in [hue, light, rich].into_iter().zip(to_hls(colour)) {
        maybe(to, value as u16);
    }
}
pub extern "win64" fn from_hls_call(hue: u16, light: u16, rich: u16) -> u32 {
    from_hls([hue, light, rich].map(|v| i32::from(v).min(240)))
}
/// Lighter or darker by so many thousandths: of what is left, or of all.
pub extern "win64" fn adjust_light(colour: u32, by: i32, scale: u32) -> u32 {
    let [hue, light, rich] = to_hls(colour & 0xff_ffff);
    let by = by.clamp(-1000, 1000);
    let light = match (scale != 0, by < 0) {
        (true, false) => light + (240 - light) * by / 1000,
        (true, true) => light + light * by / 1000,
        _ => (light + 240 * by / 1000).clamp(0, 240),
    };
    from_hls([hue, light, rich])
}

/// `ReleaseStgMedium`: how it is there, where, and an object that has it.
pub extern "win64" fn release_medium(at: *mut Word) {
    let (kind, there, holder) = (get(at.cast::<u32>()), get(at.wrapping_add(1)), get(at.wrapping_add(2)));
    if holder != 0 {
        ole::release(holder);
    } else if there != 0 {
        match kind {
            1 => crate::memory::give(there),
            // A stream and a storage are objects.
            4 | 8 => ole::release(there),
            2 => crate::memory::give(there),
            0x10 => drop(gdi::delete_object(there)),
            _ => {}
        }
    }
    put(at.cast::<u32>(), 0);
}
/// `CoSetProxyBlanket`: what is no proxy has no blanket.
pub extern "win64" fn no_proxy<const N: usize>(_: Unread<N>) -> u32 {
    com::NO_INTERFACE
}

// COMCTL32.

/// IMAGEINFO: the pictures are no bitmaps of the program's.
pub extern "win64" fn picture_info(list: Word, n: i32, to: *mut Word) -> u32 {
    let (mut width, mut height) = (0, 0);
    if n < 0 || n >= crate::common::list_count(list) || crate::common::list_size(list, &mut width, &mut height) == 0 {
        return 0;
    }
    put(to.cast(), [0 as Word; 2]);
    let rest = to.wrapping_add(2).cast::<i32>();
    put(rest.cast(), [0i32; 2]);
    put(rest.wrapping_add(2).cast(), Place::new(0, 0, width, height));
    1
}
pub extern "win64" fn icon_sized(module: Word, name: Word, width: i32, height: i32, to: *mut Word) -> u32 {
    let icon = if module == 0 { crate::sign::icon_w(0, name) } else { crate::sign::image_w(module, name, 1, width, height, 0) };
    put(to, icon);
    if icon != 0 { 0 } else { 0x8007_0715 }
}

/// TASKDIALOGCONFIG lies without gaps between its fields.
struct Fields(*const u8);
impl Fields {
    fn number(&mut self) -> u32 {
        let value = get(self.0.cast());
        self.0 = self.0.wrapping_add(4);
        value
    }
    fn word(&mut self) -> Word {
        let value = get(self.0.cast());
        self.0 = self.0.wrapping_add(WORD);
        value
    }
}
/// `TaskDialogIndirect`: a question with buttons of the program's own.
pub extern "win64" fn task(from: *const u8, pressed: *mut i32, radio: *mut i32, checked: *mut u32) -> u32 {
    let mut fields = Fields(from);
    let size = fields.number();
    let (owner, module) = (fields.word(), fields.word());
    let (_flags, common) = (fields.number(), fields.number());
    let string = |at: Word| if at >> 16 == 0 { crate::sign::string(module, at as u32).map(|units| String::from_utf16_lossy(&units)) } else { maybe_wide(at as *const u16) }.unwrap_or_default();
    let title = string(fields.word());
    let icon = fields.word();
    let (main, content) = (string(fields.word()), string(fields.word()));
    let (count, own) = (fields.number(), fields.word());
    let default = fields.number() as i32;
    if (size as usize) < either(160, 96) || count > 16 {
        return INVALID;
    }
    let mut buttons: Vec<(String, i32)> = Vec::new();
    for n in 0..count as usize {
        let mut button = Fields((own as *const u8).wrapping_add(n * (4 + WORD)));
        let id = button.number() as i32;
        // What stands under a command link's text after a new line is left out.
        let text = string(button.word());
        buttons.push((String::from(text.lines().next().unwrap_or("")), id));
    }
    for (bit, text, id) in [(1, "OK", 1), (2, "&Yes", 6), (4, "&No", 7), (16, "&Retry", 4), (8, "Cancel", 2), (32, "&Close", 8)] {
        if common & bit != 0 {
            buttons.push((text.into(), id));
        }
    }
    if buttons.is_empty() {
        buttons.push(("OK".into(), 1));
    }
    // TD_WARNING_ICON -1, TD_ERROR_ICON -2, TD_INFORMATION_ICON -3
    let sign = match icon as u16 {
        0xffff => 0x30,
        0xfffe => 0x10,
        0xfffd => 0x40,
        _ => 0,
    };
    let words = [main, content].into_iter().filter(|text| !text.is_empty()).collect::<Vec<_>>().join("\r\n\r\n");
    let first = buttons.iter().position(|button| button.1 == default).unwrap_or(0);
    let answer = crate::dialog::question(owner, &words, &title, sign, &buttons, first);
    maybe(pressed, answer);
    maybe(radio, 0);
    maybe(checked, 0);
    0
}

// DBGHELP, DWMAPI and WINSPOOL.

/// `ImageNtHeader`: where the header of a library in memory is.
pub extern "win64" fn header(base: *const u8) -> Word {
    if base.is_null() || get(base.cast::<[u8; 2]>()) != *b"MZ" {
        return 0;
    }
    let at = base.wrapping_add(get(base.wrapping_add(0x3c).cast::<u32>()) as usize);
    if get(at.cast::<[u8; 4]>()) == *b"PE\0\0" { at as Word } else { 0 }
}
/// DWM_E_COMPOSITIONDISABLED: it is WolfOS's desktop that puts windows together.
pub extern "win64" fn not_composed<const N: usize>(_: Unread<N>) -> u32 {
    0x8026_3001
}
/// `EnumPrinters`: there is none, which is no failure.
pub extern "win64" fn printers(_flags: u32, _name: Word, _level: u32, _to: Word, _most: u32, needed: *mut u32, count: *mut u32) -> u32 {
    maybe(needed, 0);
    maybe(count, 0);
    1
}
/// Shared folders of other computers: ERROR_NO_NETWORK, or this one is not connected.
pub extern "win64" fn no_network<const N: usize>(_: Unread<N>) -> u32 {
    set_error(1222);
    1222
}
pub extern "win64" fn not_connected<const N: usize>(_: Unread<N>) -> u32 {
    set_error(2250);
    2250
}
/// ERROR_INVALID_PRINTER_NAME
pub extern "win64" fn no_printer<const N: usize>(_: Unread<N>) -> u32 {
    answer(Err(1801))
}
pub extern "win64" fn no_printer_asked<const N: usize>(_: Unread<N>) -> i32 {
    set_error(1801);
    -1
}
/// `PrintDlgEx`, which says itself that there is no printer.
pub extern "win64" fn print_ex(at: *const u8) -> u32 {
    crate::dialog::message_box(get(at.wrapping_add(WORD).cast()), "WolfOS has no printer for programs.", "Print", 0x30);
    FAIL
}

// Of other libraries.

pub extern "win64" fn never<const N: usize>(_: Unread<N>) -> u32 {
    0
}
pub extern "efiapi" fn never_c(_byte: u32) -> i32 {
    0
}
/// `ReadDirectoryChanges`: ERROR_INVALID_FUNCTION, as for a volume that does
/// not tell what happens in it. Programs then look themselves.
pub extern "win64" fn not_watched<const N: usize>(_: Unread<N>) -> u32 {
    answer(Err(1))
}
pub extern "win64" fn no_key<const N: usize>(_: Unread<N>) -> Word {
    set_error(FILE_NOT_FOUND);
    Word::MAX
}
/// `GetAdaptersInfo`: ERROR_NO_DATA. WolfOS tells programs of no network card.
pub extern "win64" fn no_cards(_to: Word, _size: Word) -> u32 {
    NO_DATA
}
