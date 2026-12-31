//! How a page is to be printed, as programs for Windows say it: `DEVMODE` (ADR-0587).

use alloc::{string::String, vec::Vec};

/// Sheets by Windows' numbers: what they are called, their names in the Internet Printing
/// Protocol, and their sizes in tenths of a millimetre.
pub const SHEETS: [Sheet; 9] = [
    Sheet { number: 9, name: "A4", known: "iso_a4_210x297mm", size: (2100, 2970) },
    Sheet { number: 8, name: "A3", known: "iso_a3_297x420mm", size: (2970, 4200) },
    Sheet { number: 11, name: "A5", known: "iso_a5_148x210mm", size: (1480, 2100) },
    Sheet { number: 13, name: "B5 (JIS)", known: "jis_b5_182x257mm", size: (1820, 2570) },
    Sheet { number: 1, name: "Letter", known: "na_letter_8.5x11in", size: (2159, 2794) },
    Sheet { number: 5, name: "Legal", known: "na_legal_8.5x14in", size: (2159, 3556) },
    Sheet { number: 7, name: "Executive", known: "na_executive_7.25x10.5in", size: (1842, 2667) },
    Sheet { number: 27, name: "Envelope DL", known: "iso_dl_110x220mm", size: (1100, 2200) },
    Sheet { number: 28, name: "Envelope C5", known: "iso_c5_162x229mm", size: (1620, 2290) },
];
pub struct Sheet {
    pub number: i16,
    pub name: &'static str,
    pub known: &'static str,
    pub size: (i32, i32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Mode {
    /// Of `SHEETS`; for 0 its size is said in tenths of a millimetre.
    pub sheet: i16,
    pub size: (i32, i32),
    pub across: bool,
    pub copies: i16,
    /// 1 one side, 2 both, turned at the long edge, 3 at the short one.
    pub sides: i16,
    pub colour: bool,
    pub collate: bool,
    pub dpi: i16,
}
impl Default for Mode {
    fn default() -> Self {
        Self { sheet: SHEETS[0].number, size: SHEETS[0].size, across: false, copies: 1, sides: 1, colour: true, collate: true, dpi: DPI }
    }
}
/// As fine as WolfBridge draws, and the coarser ones a program may choose.
pub const DPI: i16 = 300;
pub const FINER: [i16; 3] = [150, 200, 300];

// What is said in it: DM_*.
const ORIENTATION: u32 = 1;
const SHEET: u32 = 2;
const HIGH: u32 = 4;
const WIDE: u32 = 8;
const COPIES: u32 = 0x100;
const QUALITY: u32 = 0x400;
const COLOUR: u32 = 0x800;
const SIDES: u32 = 0x1000;
const FINE: u32 = 0x2000;
const COLLATE: u32 = 0x8000;
const FORM: u32 = 0x1_0000;
pub const FIELDS: u32 = ORIENTATION | SHEET | HIGH | WIDE | COPIES | QUALITY | COLOUR | SIDES | FINE | COLLATE | FORM;

/// `DEVMODEW` and `DEVMODEA` differ in the length of two names.
pub const fn length(wide: bool) -> usize {
    if wide { 220 } else { 156 }
}
/// Where the numbers behind the first and the second name begin.
const fn places(wide: bool) -> (usize, usize) {
    if wide { (64, 166) } else { (32, 102) }
}

impl Mode {
    /// What the bytes say of it, over what holds without them.
    pub fn read(&mut self, bytes: &[u8], wide: bool) {
        let first = places(wide).0;
        let short = |at: usize| bytes.get(first + at..first + at + 2).map_or(0, |two| i16::from_le_bytes([two[0], two[1]]));
        let fields = short(8) as u16 as u32 | (short(10) as u16 as u32) << 16;
        let says = |field: u32| fields & field != 0;
        if says(ORIENTATION) {
            self.across = short(12) == 2;
        }
        let (high, wide_) = (short(16), short(18));
        // Who changes the sheet often leaves the size of the old one there.
        if let Some(sheet) = SHEETS.iter().find(|sheet| says(SHEET) && sheet.number == short(14)) {
            (self.sheet, self.size) = (sheet.number, sheet.size);
        } else if says(HIGH) && says(WIDE) && (200..=9000).contains(&high) && (200..=9000).contains(&wide_) {
            self.set_size((wide_.into(), high.into()));
        }
        if says(COPIES) {
            self.copies = short(22).clamp(1, 999);
        }
        if says(QUALITY) && short(26) > 0 {
            self.dpi = FINER.into_iter().find(|dpi| *dpi >= short(26)).unwrap_or(DPI);
        }
        if says(COLOUR) {
            self.colour = short(28) != 1;
        }
        if says(SIDES) {
            self.sides = short(30).clamp(1, 3);
        }
        if says(COLLATE) {
            self.collate = short(36) != 0;
        }
    }
    fn set_size(&mut self, size: (i32, i32)) {
        let near = |sheet: &&Sheet| (sheet.size.0 - size.0).abs() <= 5 && (sheet.size.1 - size.1).abs() <= 5;
        (self.sheet, self.size) = SHEETS.iter().find(near).map_or((0, size), |sheet| (sheet.number, sheet.size));
    }
    /// The bytes that say it, for this printer.
    pub fn write(&self, printer: &str, wide: bool) -> Vec<u8> {
        let mut out = alloc::vec![0; length(wide)];
        let (first, second) = places(wide);
        let name = |out: &mut Vec<u8>, at: usize, text: &str| {
            if wide {
                text.encode_utf16().take(31).enumerate().for_each(|(n, unit)| out[at + 2 * n..][..2].copy_from_slice(&unit.to_le_bytes()));
            } else {
                text.bytes().take(31).enumerate().for_each(|(n, byte)| out[at + n] = byte);
            }
        };
        name(&mut out, 0, printer);
        name(&mut out, first + 38, self.sheet().map_or("", |sheet| sheet.name));
        let mut short = |at: usize, value: i16| out[at..at + 2].copy_from_slice(&value.to_le_bytes());
        // DM_SPECVERSION, a driver's version, the size, and nothing behind it.
        for (at, value) in [(0, 0x401), (2, 0x600), (4, length(wide) as i16), (8, FIELDS as u16 as i16), (10, (FIELDS >> 16) as i16)] {
            short(first + at, value);
        }
        let numbers = [1 + i16::from(self.across), self.sheet, self.size.1 as i16, self.size.0 as i16, 100, self.copies, 7, self.dpi, 1 + i16::from(self.colour), self.sides, self.dpi, 1, self.collate.into()];
        for (n, value) in numbers.into_iter().enumerate() {
            short(first + 12 + 2 * n, value);
        }
        short(second, 0);
        out
    }
    pub fn sheet(&self) -> Option<&'static Sheet> {
        SHEETS.iter().find(|sheet| sheet.number == self.sheet)
    }
    /// Tenths of a millimetre as the page lies.
    fn lies(&self) -> (i32, i32) {
        if self.across { (self.size.1, self.size.0) } else { self.size }
    }
    pub fn millimetres(&self) -> (i32, i32) {
        let (wide, high) = self.lies();
        ((wide + 5) / 10, (high + 5) / 10)
    }
    pub fn pixels(&self) -> (i32, i32) {
        self.at(self.dpi.into())
    }
    /// In points, as a PDF has it.
    pub fn points(&self) -> (i32, i32) {
        self.at(72)
    }
    fn at(&self, dpi: i32) -> (i32, i32) {
        let (wide, high) = self.lies();
        ((wide * dpi + 127) / 254, (high * dpi + 127) / 254)
    }
    /// The sheet's name for a printer.
    pub fn known(&self) -> String {
        self.sheet().map_or_else(
            || {
                let (wide, high) = self.size;
                alloc::format!("custom_wolfos_{}.{}x{}.{}mm", wide / 10, wide % 10, high / 10, high % 10)
            },
            |sheet| sheet.known.into(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mode_is_read_as_it_was_written() {
        for wide in [false, true] {
            let mode = Mode { sheet: 11, size: (1480, 2100), across: true, copies: 3, sides: 2, colour: false, collate: false, dpi: 200 };
            let bytes = mode.write("ofis", wide);
            assert_eq!(bytes.len(), length(wide));
            let mut read = Mode::default();
            read.read(&bytes, wide);
            assert_eq!(read, mode);
            // Cut off anywhere it still says something sensible.
            (0..bytes.len()).for_each(|count| Mode::default().read(&bytes[..count], wide));
            // What it does not name stays.
            let mut some = bytes.clone();
            some[places(wide).0 + 8..][..4].copy_from_slice(&ORIENTATION.to_le_bytes());
            let mut read = Mode::default();
            read.read(&some, wide);
            assert_eq!(read, Mode { across: true, ..Mode::default() });
            // Another sheet, with the old one's size.
            some.copy_from_slice(&bytes);
            some[places(wide).0 + 14] = 1;
            read.read(&some, wide);
            assert_eq!((read.sheet, read.size), (1, (2159, 2794)));
            let own = Mode { sheet: 0, size: (1005, 1500), ..mode };
            read.read(&own.write("ofis", wide), wide);
            assert_eq!(read, own);
        }
    }
    #[test]
    fn a_page_has_its_size_in_pixels_and_points() {
        let mut mode = Mode::default();
        assert_eq!((mode.pixels(), mode.points(), mode.millimetres()), ((2480, 3508), (595, 842), (210, 297)));
        mode.across = true;
        assert_eq!((mode.pixels(), mode.points()), ((3508, 2480), (842, 595)));
        mode.set_size((2098, 2972));
        assert_eq!((mode.sheet, mode.known().as_str()), (9, "iso_a4_210x297mm"));
        mode.set_size((1005, 1500));
        assert_eq!((mode.sheet, mode.known().as_str()), (0, "custom_wolfos_100.5x150.0mm"));
    }
}
