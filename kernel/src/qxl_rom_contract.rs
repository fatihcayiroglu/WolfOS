//! Pure QXL ROM mode-list contract (allocation-free, no I/O).
//!
//! Layout follows the SPICE protocol `qxl_dev.h` (Red Hat, spice-proto):
//! `QXLRom` is a packed header beginning with the "QXRO" magic, the
//! stable revision in `id` (1..=4), the current mode id, and
//! `modes_offset` pointing at `QXLModes { n_modes, QXLMode modes[] }`
//! (32-byte packed entries). This stage parses and validates that mode
//! list fail-closed; mapping the ROM BAR or setting a QXL mode is a
//! later live stage and is not claimed here.
//!
//! No mode from this list may be driven until a live stage applies it
//! and readback proves the scanout, mirroring the display catalog's
//! proof rules. Refresh fields (`x_mili`/`y_mili`, millihertz in the
//! QXL ABI) are carried as data only and never promoted to a verified
//! refresh rate by this parser.
#![allow(dead_code)]

pub const ROM_MAGIC: [u8; 4] = *b"QXRO";
pub const ROM_HEADER_BYTES: usize = 52;
pub const ROM_REV2_APPENDED_END: usize = 69;
pub const MAX_MODES: usize = 64;
pub const MODE_BYTES: usize = 32;
/// Revision IDs from qxl_dev.h: STABLE_V04=1, V06=2, V10=3, V12=4.
pub const REVISION_MIN: u32 = 1;
pub const REVISION_MAX: u32 = 4;

const OFF_ID: usize = 4;
const OFF_MODE: usize = 20;
const OFF_MODES_OFFSET: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QxlRomError {
    TooShort,
    BadMagic,
    UnsupportedRevision,
    ModesOutOfBounds,
    ModeCountExcessive,
    BadModeGeometry,
    BadBitsPerPixel,
    BadStride,
    BadOrientation,
    CurrentModeOutOfRange,
}

impl QxlRomError {
    pub const fn label(self) -> &'static str {
        match self {
            Self::TooShort => "too_short",
            Self::BadMagic => "bad_magic",
            Self::UnsupportedRevision => "unsupported_revision",
            Self::ModesOutOfBounds => "modes_out_of_bounds",
            Self::ModeCountExcessive => "mode_count_excessive",
            Self::BadModeGeometry => "bad_mode_geometry",
            Self::BadBitsPerPixel => "bad_bits_per_pixel",
            Self::BadStride => "bad_stride",
            Self::BadOrientation => "bad_orientation",
            Self::CurrentModeOutOfRange => "current_mode_out_of_range",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QxlModeInfo {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub bits_per_pixel: u32,
    pub stride_bytes: u32,
    pub x_millihz: u32,
    pub y_millihz: u32,
    pub orientation: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QxlModesInfo {
    pub revision: u32,
    pub current_mode_id: u32,
    modes: [QxlModeInfo; MAX_MODES],
    len: usize,
}

impl QxlModesInfo {
    pub fn modes(&self) -> &[QxlModeInfo] {
        &self.modes[..self.len]
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    /// The mode the ROM says is current, resolved only when it is one
    /// of the enumerated modes.
    pub fn current_mode(&self) -> Option<QxlModeInfo> {
        self.modes[..self.len]
            .iter()
            .copied()
            .find(|mode| mode.id == self.current_mode_id)
    }
}

const EMPTY_MODE: QxlModeInfo = QxlModeInfo {
    id: 0,
    width: 0,
    height: 0,
    bits_per_pixel: 0,
    stride_bytes: 0,
    x_millihz: 0,
    y_millihz: 0,
    orientation: 0,
};

fn u32le(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

/// Parse and validate the ROM mode list. `rom` is the bounded ROM BAR
/// window; anything outside the declared modes region is ignored, but
/// every declared mode must validate or the whole parse refuses.
pub fn parse_rom_modes(rom: &[u8]) -> Result<QxlModesInfo, QxlRomError> {
    if rom.len() < ROM_HEADER_BYTES {
        return Err(QxlRomError::TooShort);
    }
    if rom[..4] != ROM_MAGIC {
        return Err(QxlRomError::BadMagic);
    }
    let revision = u32le(rom, OFF_ID);
    if !(REVISION_MIN..=REVISION_MAX).contains(&revision) {
        return Err(QxlRomError::UnsupportedRevision);
    }
    // qxl-2 appended fields (through slot_generation at offset 68)
    // exist only from revision 2 on; revision 1 ends at mm_clock.
    if revision >= 2 && rom.len() < ROM_REV2_APPENDED_END {
        return Err(QxlRomError::TooShort);
    }
    let current_mode_id = u32le(rom, OFF_MODE);
    let modes_offset = u32le(rom, OFF_MODES_OFFSET) as usize;
    let Some(modes_end) = modes_offset.checked_add(4) else {
        return Err(QxlRomError::ModesOutOfBounds);
    };
    if modes_end > rom.len() {
        return Err(QxlRomError::ModesOutOfBounds);
    }
    let n_modes = u32le(rom, modes_offset) as usize;
    if n_modes > MAX_MODES {
        return Err(QxlRomError::ModeCountExcessive);
    }
    let modes_bytes = n_modes
        .checked_mul(MODE_BYTES)
        .ok_or(QxlRomError::ModesOutOfBounds)?;
    let Some(list_end) = modes_end.checked_add(modes_bytes) else {
        return Err(QxlRomError::ModesOutOfBounds);
    };
    if list_end > rom.len() {
        return Err(QxlRomError::ModesOutOfBounds);
    }
    if n_modes == 0 || current_mode_id as usize >= n_modes {
        return Err(QxlRomError::CurrentModeOutOfRange);
    }
    let mut modes = [EMPTY_MODE; MAX_MODES];
    for index in 0..n_modes {
        let base = modes_end + index * MODE_BYTES;
        let mode = QxlModeInfo {
            id: u32le(rom, base),
            width: u32le(rom, base + 4),
            height: u32le(rom, base + 8),
            bits_per_pixel: u32le(rom, base + 12),
            stride_bytes: u32le(rom, base + 16),
            x_millihz: u32le(rom, base + 20),
            y_millihz: u32le(rom, base + 24),
            orientation: u32le(rom, base + 28),
        };
        validate_mode(&mode)?;
        modes[index] = mode;
    }
    Ok(QxlModesInfo {
        revision,
        current_mode_id,
        modes,
        len: n_modes,
    })
}

fn validate_mode(mode: &QxlModeInfo) -> Result<(), QxlRomError> {
    if mode.width == 0
        || mode.height == 0
        || mode.width > 16384
        || mode.height > 16384
    {
        return Err(QxlRomError::BadModeGeometry);
    }
    let bytes_per_pixel = match mode.bits_per_pixel {
        8 => 1,
        16 => 2,
        24 => 3,
        32 => 4,
        _ => return Err(QxlRomError::BadBitsPerPixel),
    };
    let minimum_stride = mode
        .width
        .checked_mul(bytes_per_pixel)
        .ok_or(QxlRomError::BadStride)?;
    if mode.stride_bytes < minimum_stride {
        return Err(QxlRomError::BadStride);
    }
    if mode.orientation > 3 {
        return Err(QxlRomError::BadOrientation);
    }
    // Millihertz fields are data, but absurd values indicate a corrupt
    // or misaligned list rather than a real mode.
    if mode.x_millihz > 2_000_000 || mode.y_millihz > 2_000_000 {
        return Err(QxlRomError::BadModeGeometry);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn rom(revision: u32, current: u32, modes: &[(u32, u32, u32, u32, u32, u32, u32, u32)]) -> Vec<u8> {
        let modes_offset = 128usize;
        let mut bytes = vec![0u8; modes_offset + 4 + modes.len() * MODE_BYTES];
        bytes[..4].copy_from_slice(&ROM_MAGIC);
        put_u32(&mut bytes, OFF_ID, revision);
        put_u32(&mut bytes, OFF_MODE, current);
        put_u32(&mut bytes, OFF_MODES_OFFSET, modes_offset as u32);
        put_u32(&mut bytes, modes_offset, modes.len() as u32);
        for (index, mode) in modes.iter().enumerate() {
            let base = modes_offset + 4 + index * MODE_BYTES;
            let fields = [
                mode.0, mode.1, mode.2, mode.3, mode.4, mode.5, mode.6, mode.7,
            ];
            for (field, value) in fields.iter().enumerate() {
                put_u32(&mut bytes, base + field * 4, *value);
            }
        }
        bytes
    }

    fn good_modes() -> [(u32, u32, u32, u32, u32, u32, u32, u32); 3] {
        [
            // id, x, y, bits, stride, x_mili, y_mili, orientation
            (0, 1024, 768, 32, 4096, 60_000, 60_000, 0),
            (1, 1920, 1080, 32, 7680, 60_000, 60_000, 0),
            (2, 800, 600, 8, 800, 0, 0, 1),
        ]
    }

    #[test]
    fn valid_rom_enumerates_modes_and_resolves_current() {
        let info = parse_rom_modes(&rom(4, 1, &good_modes())).unwrap();
        assert_eq!(info.revision, 4);
        assert_eq!(info.current_mode_id, 1);
        assert_eq!(info.len(), 3);
        assert!(!info.is_empty());
        let current = info.current_mode().unwrap();
        assert_eq!(
            (current.width, current.height, current.stride_bytes),
            (1920, 1080, 7680),
        );
        assert_eq!(info.modes()[2].bits_per_pixel, 8);
        assert_eq!(info.modes()[2].orientation, 1);
    }

    #[test]
    fn revision1_short_header_is_accepted_rev2_requires_appended_fields() {
        // Revision 1 ROM ends at mm_clock (52 bytes); modes list right
        // after a minimal header still parses.
        let mut bytes = rom(1, 0, &good_modes()[..1]);
        bytes.truncate(128);
        // Rebuild compactly: header 52 bytes then modes at offset 52.
        let mut compact = vec![0u8; 52 + 4 + MODE_BYTES];
        compact[..4].copy_from_slice(&ROM_MAGIC);
        put_u32(&mut compact, OFF_ID, 1);
        put_u32(&mut compact, OFF_MODE, 0);
        put_u32(&mut compact, OFF_MODES_OFFSET, 52);
        put_u32(&mut compact, 52, 1);
        let m0 = good_modes()[0];
        let fields0 = [m0.0, m0.1, m0.2, m0.3, m0.4, m0.5, m0.6, m0.7];
        for (field, value) in fields0.iter().enumerate() {
            put_u32(&mut compact, 56 + field * 4, *value);
        }
        assert!(parse_rom_modes(&compact).is_ok());
        // At revision 2 the appended fields (through offset 68) must
        // exist: a 60-byte window refuses as TooShort before any mode
        // bounds are consulted, while revision 1 proceeds to bounds.
        let mut short = compact.clone();
        short.truncate(60);
        put_u32(&mut short, OFF_ID, 2);
        assert_eq!(parse_rom_modes(&short), Err(QxlRomError::TooShort));
        put_u32(&mut short, OFF_ID, 1);
        assert_eq!(
            parse_rom_modes(&short),
            Err(QxlRomError::ModesOutOfBounds),
        );
        let _ = &mut bytes;
    }

    #[test]
    fn bad_magic_revision_and_truncation_refuse() {
        let mut bytes = rom(4, 0, &good_modes());
        bytes[0] = b'X';
        assert_eq!(parse_rom_modes(&bytes), Err(QxlRomError::BadMagic));
        for revision in [0, 5, u32::MAX] {
            assert_eq!(
                parse_rom_modes(&rom(revision, 0, &good_modes())),
                Err(QxlRomError::UnsupportedRevision),
            );
        }
        assert_eq!(parse_rom_modes(&rom(4, 0, &good_modes())[..40]),
                   Err(QxlRomError::TooShort));
        assert_eq!(parse_rom_modes(&[]), Err(QxlRomError::TooShort));
        assert!(QxlRomError::BadMagic.label() == "bad_magic");
    }

    #[test]
    fn modes_region_bounds_and_count_are_fail_closed() {
        // modes_offset beyond the window.
        let mut bytes = rom(4, 0, &good_modes());
        put_u32(&mut bytes, OFF_MODES_OFFSET, 10_000);
        assert_eq!(parse_rom_modes(&bytes), Err(QxlRomError::ModesOutOfBounds));
        // Declared count runs past the window end.
        let mut bytes = rom(4, 0, &good_modes());
        put_u32(&mut bytes, 128, 4);
        assert_eq!(parse_rom_modes(&bytes), Err(QxlRomError::ModesOutOfBounds));
        // Absurd count refuses before any per-mode work.
        let mut bytes = rom(4, 0, &good_modes());
        put_u32(&mut bytes, 128, (MAX_MODES + 1) as u32);
        assert_eq!(parse_rom_modes(&bytes), Err(QxlRomError::ModeCountExcessive));
        // Offset arithmetic near u32::MAX cannot wrap into the window.
        let mut bytes = rom(4, 0, &good_modes());
        put_u32(&mut bytes, OFF_MODES_OFFSET, u32::MAX - 1);
        assert_eq!(parse_rom_modes(&bytes), Err(QxlRomError::ModesOutOfBounds));
    }

    #[test]
    fn each_mode_field_is_validated_and_current_must_resolve() {
        let mut modes = good_modes();
        modes[1].1 = 0; // zero width
        assert_eq!(parse_rom_modes(&rom(4, 0, &modes)),
                   Err(QxlRomError::BadModeGeometry));
        let mut modes = good_modes();
        modes[1].2 = 16_385; // oversized height
        assert_eq!(parse_rom_modes(&rom(4, 0, &modes)),
                   Err(QxlRomError::BadModeGeometry));
        let mut modes = good_modes();
        modes[1].3 = 7; // unsupported depth
        assert_eq!(parse_rom_modes(&rom(4, 0, &modes)),
                   Err(QxlRomError::BadBitsPerPixel));
        let mut modes = good_modes();
        modes[1].4 = 1920 * 4 - 4; // stride below one row of pixels
        assert_eq!(parse_rom_modes(&rom(4, 0, &modes)),
                   Err(QxlRomError::BadStride));
        let mut modes = good_modes();
        modes[2].4 = 799; // 8bpp row needs at least width bytes
        assert_eq!(parse_rom_modes(&rom(4, 0, &modes)),
                   Err(QxlRomError::BadStride));
        let mut modes = good_modes();
        modes[0].7 = 4; // orientation enum is 0..=3
        assert_eq!(parse_rom_modes(&rom(4, 0, &modes)),
                   Err(QxlRomError::BadOrientation));
        let mut modes = good_modes();
        modes[2].5 = 3_000_000; // absurd millihertz field
        assert_eq!(parse_rom_modes(&rom(4, 0, &modes)),
                   Err(QxlRomError::BadModeGeometry));
        // Current mode must be one of the enumerated modes.
        assert_eq!(parse_rom_modes(&rom(4, 3, &good_modes())),
                   Err(QxlRomError::CurrentModeOutOfRange));
        assert_eq!(parse_rom_modes(&rom(4, 0, &[])),
                   Err(QxlRomError::CurrentModeOutOfRange));
    }

    #[test]
    fn labels_are_stable() {
        for (error, label) in [
            (QxlRomError::TooShort, "too_short"),
            (QxlRomError::BadMagic, "bad_magic"),
            (QxlRomError::UnsupportedRevision, "unsupported_revision"),
            (QxlRomError::ModesOutOfBounds, "modes_out_of_bounds"),
            (QxlRomError::ModeCountExcessive, "mode_count_excessive"),
            (QxlRomError::BadModeGeometry, "bad_mode_geometry"),
            (QxlRomError::BadBitsPerPixel, "bad_bits_per_pixel"),
            (QxlRomError::BadStride, "bad_stride"),
            (QxlRomError::BadOrientation, "bad_orientation"),
            (QxlRomError::CurrentModeOutOfRange, "current_mode_out_of_range"),
        ] {
            assert_eq!(error.label(), label);
        }
    }
}
