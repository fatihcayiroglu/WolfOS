//! What a touchpad's reports are like (ADR-0477): a HID touchpad (HID Usage
//! Tables 1.5, chapter 16, as laptops' precision touchpads use it) tells
//! where up to five fingers are, once it was told not to act as a mouse.
//!
//! A pad that leaves out what is needed to follow fingers, their size on the
//! glass above all, is none: it stays the mouse that it says it is as well.
//!
//! A touch screen (ADR-0485) tells of fingers in the same way. It need not say
//! how large it is.

use wolfos_model::touchpad::{Contact, FINGERS};

use super::{self as report, Field, Item, MainKind, PAGE_BUTTON, PAGE_GENERIC_DESKTOP, ReportError};

const PAGE_DIGITIZER: u16 = 0x0d;
const TOUCH_SCREEN: u16 = 0x04;
const TOUCH_PAD: u16 = 0x05;
const FINGER: u16 = 0x22;
const TIP: u16 = 0x42;
const CONFIDENCE: u16 = 0x47;
const CONTACT_ID: u16 = 0x51;
const INPUT_MODE: u16 = 0x52;
const CONTACT_COUNT: u16 = 0x54;
const SURFACE_SWITCH: u16 = 0x57;
const BUTTON_SWITCH: u16 = 0x58;
/// Input Mode: a touch screen, and a touchpad, that tells of fingers.
const MODE_TOUCH_SCREEN: u8 = 2;
const MODE_TOUCHPAD: u8 = 3;
/// What a screen that does not say its size is taken for: 25 cm each way.
const SCREEN: i32 = 25_000;

/// The longest feature report written, with its ID.
pub const TOLD: usize = 16;

/// Some bits of a report's body, without a sign.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Spot {
    at: u32,
    size: u32,
}

impl Spot {
    fn of(field: &Field, index: u32) -> Self {
        Self { at: field.bit_offset + index * field.size, size: field.size }
    }
    fn read(self, body: &[u8]) -> Option<u32> {
        report::bits(body, self.at, self.size, false).map(|value| value as u32)
    }
    fn set(self, body: &mut [u8], value: u8) -> Option<()> {
        for bit in (0..self.size).filter(|&bit| bit < 8 && value >> bit & 1 != 0) {
            let at = self.at + bit;
            *body.get_mut(at as usize / 8)? |= 1 << (at % 8);
        }
        Some(())
    }
}

/// A coordinate: where it is, its range, and that range in hundredths of a
/// millimetre.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Axis {
    spot: Spot,
    min: i32,
    max: i32,
    long: i32,
}

impl Axis {
    fn of(item: &Item<'_>, index: u32) -> Option<Self> {
        let screen = item.field.application == TOUCH_SCREEN;
        let long = Self::long(item, if screen { 300_000 } else { 50_000 }).or(screen.then_some(SCREEN))?;
        let (min, max) = (item.field.logical_min, item.field.logical_max);
        (max > min).then_some(Self { spot: Spot::of(item.field, index), min, max, long })
    }

    /// Between one centimetre and `most`.
    fn long(item: &Item<'_>, most: i32) -> Option<i32> {
        let unit: i64 = match item.span.unit {
            0x11 => 1000, // cm
            0x13 => 2540, // inch
            _ => return None,
        };
        // Four bits with a sign, however many the item has.
        let exponent = ((item.span.exponent & 0xf) as i32 ^ 8) - 8;
        let far = (i64::from(item.span.max) - i64::from(item.span.min)) * unit;
        let ten = 10i64.checked_pow(exponent.unsigned_abs())?;
        let long = if exponent < 0 { far / ten } else { far.checked_mul(ten)? };
        i32::try_from(long).ok().filter(|long| (1000..=most).contains(long))
    }
    fn read(self, body: &[u8]) -> Option<i32> {
        let at = report::bits(body, self.spot.at, self.spot.size, self.min < 0)?.clamp(self.min, self.max);
        let (at, all) = (i64::from(at) - i64::from(self.min), i64::from(self.max) - i64::from(self.min));
        Some((at * i64::from(self.long) / all) as i32)
    }
}

#[derive(Clone, Copy, Default)]
struct Parts {
    tip: Option<Spot>,
    sure: Option<Spot>,
    id: Option<Spot>,
    x: Option<Axis>,
    y: Option<Axis>,
}

/// One finger's place in a report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Slot {
    tip: Spot,
    /// Whether it is a finger, not a palm.
    sure: Option<Spot>,
    id: Spot,
    x: Axis,
    y: Axis,
}

impl Slot {
    fn of(parts: &Parts) -> Option<Self> {
        Some(Self { tip: parts.tip?, sure: parts.sure, id: parts.id?, x: parts.x?, y: parts.y? })
    }
    fn read(&self, body: &[u8]) -> Option<Contact> {
        let there = self.tip.read(body)? != 0 && self.sure.is_none_or(|sure| sure.read(body).is_some_and(|sure| sure != 0));
        if !there {
            return None;
        }
        Some(Contact { id: self.id.read(body)?, x: self.x.read(body)?, y: self.y.read(body)? })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// A screen, not a pad.
    pub screen: bool,
    id: u8,
    bits: u32,
    slots: [Option<Slot>; FINGERS],
    count: Option<Spot>,
    button: Option<Spot>,
    mode: Option<Mode>,
}

/// The feature report that makes the pad tell of fingers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Mode {
    id: u8,
    spot: Spot,
    /// What must stay on if it is in the same report.
    on: [Option<Spot>; 2],
    bits: u32,
}

/// One report, as `Frames` takes it.
pub struct Report {
    pub said: u32,
    pub pressed: bool,
    pub slots: [Option<Contact>; FINGERS],
    pub len: usize,
}

/// The touchpad or touch screen that `descriptor` tells of, if one is among
/// what it does; the first, if it is both.
pub fn layout(descriptor: &[u8]) -> Result<Option<Layout>, ReportError> {
    let mut id = None;
    let mut parts = [Parts::default(); FINGERS];
    let (mut group, mut slots, mut bits) = (0, 0, 0);
    let (mut count, mut button) = (None, None);
    let mut mode: Option<Mode> = None;
    let mut switches = [None::<(u8, Spot)>; 2];
    let mut lengths = [(0u8, 0u32); report::MAX_IDS];
    report::walk(descriptor, &mut |item| {
        let field = item.field;
        let end = field.bit_offset + field.size * field.count;
        if item.kind == MainKind::Feature {
            if let Some(length) = lengths.iter_mut().find(|(id, bits)| *bits == 0 || *id == field.report_id) {
                *length = (field.report_id, end);
            }
        } else if item.kind != MainKind::Input || field.application_page != PAGE_DIGITIZER || !matches!(field.application, TOUCH_PAD | TOUCH_SCREEN) {
            return Ok(());
        } else if *id.get_or_insert((field.application, field.report_id)) != (field.application, field.report_id) {
            // Another report of the pad's, which tells of something else.
            return Ok(());
        } else {
            bits = end;
        }
        if field.is_constant() || !field.is_variable() {
            return Ok(());
        }
        // A field may hold several things, but never more than it names.
        for index in 0..field.count.min(report::MAX_USAGES as u32) {
            let Some(usage) = field.usage_of(index) else { break };
            let spot = Spot::of(field, index);
            if item.kind == MainKind::Feature {
                match (field.usage_page, usage) {
                    (PAGE_DIGITIZER, INPUT_MODE) if mode.is_none() => {
                        mode = Some(Mode { id: field.report_id, spot, on: [None; 2], bits: 0 });
                    }
                    (PAGE_DIGITIZER, SURFACE_SWITCH) => switches[0] = Some((field.report_id, spot)),
                    (PAGE_DIGITIZER, BUTTON_SWITCH) => switches[1] = Some((field.report_id, spot)),
                    _ => {}
                }
                continue;
            }
            match (field.usage_page, usage) {
                (PAGE_DIGITIZER, CONTACT_COUNT) => {
                    count.get_or_insert(spot);
                    continue;
                }
                (PAGE_BUTTON, 1) => {
                    button.get_or_insert(spot);
                    continue;
                }
                _ => {}
            }
            let (number, page, of) = item.group;
            if (page, of) != (PAGE_DIGITIZER, FINGER) {
                continue;
            }
            if number != group {
                (group, slots) = (number, slots + 1);
            }
            // More fingers than are followed.
            let Some(parts) = parts.get_mut(slots - 1) else { continue };
            match (field.usage_page, usage) {
                (PAGE_DIGITIZER, TIP) => parts.tip = Some(spot),
                (PAGE_DIGITIZER, CONFIDENCE) => parts.sure = Some(spot),
                (PAGE_DIGITIZER, CONTACT_ID) => parts.id = Some(spot),
                (PAGE_GENERIC_DESKTOP, report::USAGE_X) if !field.is_relative() => parts.x = Axis::of(item, index),
                (PAGE_GENERIC_DESKTOP, report::USAGE_Y) if !field.is_relative() => parts.y = Axis::of(item, index),
                _ => {}
            }
        }
        Ok(())
    })?;
    let slots = parts.map(|parts| Slot::of(&parts));
    let Some((application, id)) = id.filter(|_| slots[0].is_some()) else { return Ok(None) };
    if let Some(mode) = &mut mode {
        mode.on = switches.map(|switch| switch.filter(|(id, _)| *id == mode.id).map(|(_, spot)| spot));
        mode.bits = lengths.iter().find(|(id, _)| *id == mode.id).map_or(0, |(_, bits)| *bits);
    }
    Ok(Some(Layout { screen: application == TOUCH_SCREEN, id, bits, slots, count, button, mode }))
}

impl Layout {
    /// How large it is, in hundredths of a millimetre.
    pub fn size(&self) -> (i32, i32) {
        self.slots[0].map_or((SCREEN, SCREEN), |slot| (slot.x.long, slot.y.long))
    }

    /// How long its reports are.
    pub fn bytes(&self) -> usize {
        self.bits.div_ceil(8) as usize + usize::from(self.id != 0)
    }

    /// The feature report's ID and what to write, as the first so many bytes,
    /// for the pad to tell of fingers; none if it always does. An error if it
    /// is too long.
    pub fn mode(&self) -> Result<Option<(u8, [u8; TOLD], usize)>, &'static str> {
        let Some(mode) = &self.mode else { return Ok(None) };
        let first = usize::from(mode.id != 0);
        let length = mode.bits.div_ceil(8) as usize + first;
        let mut told = [0u8; TOLD];
        let body = told.get_mut(first..length).ok_or("touchpad_mode_too_long")?;
        let spots = [(Some(mode.spot), if self.screen { MODE_TOUCH_SCREEN } else { MODE_TOUCHPAD }), (mode.on[0], 1), (mode.on[1], 1)];
        for (spot, value) in spots.into_iter().filter_map(|(spot, value)| Some((spot?, value))) {
            spot.set(body, value).ok_or("touchpad_mode_too_long")?;
        }
        if first == 1 {
            told[0] = mode.id;
        }
        Ok(Some((mode.id, told, length)))
    }

    /// Read one report; None if it is another kind or too short.
    pub fn read(&self, bytes: &[u8]) -> Option<Report> {
        let body = match self.id {
            0 => bytes,
            id => bytes.split_first().filter(|(first, _)| **first == id)?.1,
        };
        if body.len() * 8 < self.bits as usize {
            return None;
        }
        let len = self.slots.iter().take_while(|slot| slot.is_some()).count();
        Some(Report {
            said: match self.count {
                Some(count) => count.read(body)?,
                None => len as u32,
            },
            pressed: self.button.and_then(|button| button.read(body)).is_some_and(|down| down != 0),
            slots: self.slots.map(|slot| slot.and_then(|slot| slot.read(body))),
            len,
        })
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    /// A finger of a precision touchpad: 1 bit each for confidence and tip,
    /// 6 of an ID, then X and Y in 16 bits.
    fn finger(unit: &[u8]) -> Vec<u8> {
        let mut out = std::vec![
            0x05, 0x0d, 0x09, 0x22, 0xa1, 0x02, 0x15, 0x00, 0x25, 0x01, 0x09, 0x47, 0x09, 0x42, 0x95, 0x02, 0x75, 0x01, 0x81, 0x02,
            0x95, 0x01, 0x75, 0x06, 0x25, 0x3f, 0x09, 0x51, 0x81, 0x02,
            0x05, 0x01, 0x75, 0x10, 0x26, 0xa0, 0x0f,
        ];
        out.extend(unit); // to 4000: 100 by 60 mm
        out.extend([0x35, 0x00, 0x46, 0xe8, 0x03, 0x09, 0x30, 0x81, 0x02, 0x46, 0x58, 0x02, 0x09, 0x31, 0x81, 0x02, 0xc0]);
        out
    }

    const MOUSE: [u8; 48] = [
        0x05, 0x01, 0x09, 0x02, 0xa1, 0x01, 0x85, 0x01, 0x09, 0x01, 0xa1, 0x00, 0x05, 0x09, 0x19, 0x01, 0x29, 0x08, 0x15, 0x00,
        0x25, 0x01, 0x75, 0x01, 0x95, 0x08, 0x81, 0x02, 0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x15, 0x81, 0x25, 0x7f, 0x75, 0x08,
        0x95, 0x02, 0x81, 0x06, 0xc0, 0xc0, 0x05, 0x0d,
    ];

    /// `fingers` fingers in tenths of a millimetre, a mouse before them, and
    /// the certificate and the mode after, the mode's report shared with the
    /// switches.
    fn pad(fingers: usize, unit: &[u8]) -> Vec<u8> {
        let mut out = MOUSE.to_vec();
        out.extend([0x09, 0x05, 0xa1, 0x01, 0x85, 0x04]);
        for _ in 0..fingers { out.extend(finger(unit)); }
        out.extend([
            0x05, 0x0d, 0x55, 0x0c, 0x66, 0x01, 0x10, 0x27, 0xff, 0xff, 0, 0, 0x75, 0x10, 0x95, 0x01, 0x09, 0x56, 0x81, 0x02, // scan time
            0x25, 0x7f, 0x75, 0x07, 0x09, 0x54, 0x81, 0x02, // contact count
            0x05, 0x09, 0x09, 0x01, 0x25, 0x01, 0x75, 0x01, 0x81, 0x02, // the button
            0x05, 0x0d, 0x85, 0x05, 0x09, 0x55, 0x25, 0x0f, 0x75, 0x08, 0xb1, 0x02, // contact count maximum
            0x06, 0x00, 0xff, 0x85, 0x06, 0x09, 0xc5, 0x26, 0xff, 0x00, 0x96, 0x00, 0x01, 0xb1, 0x02, 0xc0, // certificate
            0x05, 0x0d, 0x09, 0x0e, 0xa1, 0x01, 0x85, 0x07, 0x09, 0x22, 0xa1, 0x02, 0x09, 0x52, 0x25, 0x0a, 0x95, 0x01, 0xb1, 0x02, 0xc0,
            0x09, 0x22, 0xa1, 0x00, 0x09, 0x57, 0x09, 0x58, 0x75, 0x01, 0x95, 0x02, 0x25, 0x01, 0xb1, 0x02, 0x95, 0x06, 0xb1, 0x03, 0xc0, 0xc0,
        ]);
        out
    }

    const TENTHS: [u8; 4] = [0x55, 0x0e, 0x65, 0x11];

    #[test]
    fn a_precision_touchpad_tells_of_five_fingers() {
        let pad = layout(&pad(5, &TENTHS)).unwrap().unwrap();
        assert_eq!(pad.bytes(), 1 + 5 * 5 + 3);
        let mut told = [0; TOLD];
        told[..3].copy_from_slice(&[7, 3, 3]);
        assert_eq!(pad.mode(), Ok(Some((7, told, 3))));
        let mut bytes = std::vec![4u8];
        for (flags, x, y) in [(3 | 9 << 2, 4000u16, 0u16), (1 | 4 << 2, 1, 1), (2 | 5 << 2, 7, 7), (3 | 63 << 2, 2000, 65535), (0, 0, 0)] {
            bytes.push(flags);
            bytes.extend(x.to_le_bytes());
            bytes.extend(y.to_le_bytes());
        }
        bytes.extend([0, 0, 4 | 0x80]);
        let report = pad.read(&bytes).unwrap();
        // A palm, one without a tip, and one past the edge.
        let at = |id, x, y| Some(Contact { id, x, y });
        assert_eq!((report.said, report.pressed, report.len), (4, true, 5));
        assert_eq!(report.slots, [at(9, 10_000, 0), None, None, at(63, 5000, 6000), None]);
        for wrong in [&bytes[..bytes.len() - 1], &bytes[1..], &[]] {
            assert!(pad.read(wrong).is_none());
        }
    }

    #[test]
    fn inches_and_fewer_fingers() {
        // Hundredths of an inch, its exponent as a signed byte.
        let pad = layout(&pad(2, &[0x55, 0xfe, 0x65, 0x13])).unwrap().unwrap();
        let report = pad.read(&[4, 3, 0xa0, 0x0f, 0, 0, 3, 0, 0, 0xa0, 0x0f, 0, 0, 2]).unwrap();
        assert_eq!((report.len, report.said, report.pressed), (2, 2, false));
        assert_eq!(report.slots[..2], [Some(Contact { id: 0, x: 25_400, y: 0 }), Some(Contact { id: 0, x: 0, y: 15_240 })]);
    }

    #[test]
    fn what_is_no_touchpad_stays_a_mouse() {
        let mouse = &MOUSE[..46];
        assert_eq!(layout(mouse), Ok(None));
        // No unit, one of an angle, and a pad ten kilometres wide.
        for unit in [&[][..], &[0x55, 0x0e, 0x65, 0x12], &[0x55, 0x04, 0x65, 0x11]] {
            let bytes = pad(5, unit);
            assert_eq!(layout(&bytes), Ok(None));
            let mouse = report::pointer_layout(&report::parse(&bytes).unwrap()).unwrap();
            assert_eq!(report::decode_pointer(&mouse, &[1, 1, 2, 0xff]).unwrap().y, -1);
        }
        assert_eq!(layout(&pad(5, &TENTHS)[..200]), Err(ReportError::UnclosedCollection));
    }

    #[test]
    fn a_touch_screen_need_not_say_its_size() {
        let as_screen = |mut bytes: Vec<u8>| {
            // Its application, right after the mouse's.
            assert_eq!(bytes[48..50], [0x09, 0x05]);
            bytes[49] = 0x04;
            layout(&bytes).unwrap().unwrap()
        };
        let (sized, plain) = (as_screen(pad(2, &TENTHS)), as_screen(pad(2, &[])));
        assert!(sized.screen && !layout(&pad(2, &TENTHS)).unwrap().unwrap().screen);
        assert_eq!((sized.size(), plain.size()), ((10_000, 6_000), (SCREEN, SCREEN)));
        assert_eq!(sized.mode().unwrap().unwrap().1[1], 2);
        let report = plain.read(&[4, 3, 0xa0, 0x0f, 0, 0, 3, 0, 0, 0xa0, 0x0f, 0, 0, 2]).unwrap();
        assert_eq!(report.slots[0], Some(Contact { id: 0, x: SCREEN, y: 0 }));
    }

    /// Whatever a device says, nothing is read or written outside.
    #[test]
    fn any_change_to_a_descriptor_is_refused_or_read_safely() {
        let good = pad(5, &TENTHS);
        for at in 0..good.len() {
            for value in [0, 1, 7, 0x20, 0x7f, 0x80, 0x95, 0xff, good[at] ^ 0x10] {
                let mut bytes = good.clone();
                bytes[at] = value;
                let Ok(Some(pad)) = layout(&bytes) else { continue };
                let _ = pad.mode();
                for report in [[0u8; 64], [0xff; 64], [4; 64]] {
                    for length in [0, 5, 29, 64] { let _ = pad.read(&report[..length]); }
                }
            }
        }
    }
}
