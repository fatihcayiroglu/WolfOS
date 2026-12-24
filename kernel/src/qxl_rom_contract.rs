//! Pure QXL ROM mode-list contract (allocation-free, no I/O).
//!
//! Layout follows the SPICE protocol `qxl_dev.h` (Red Hat, spice-proto)
//! as written by QEMU's `hw/display/qxl.c`: `QXLRom` is a packed header
//! beginning with the "QXRO" magic; the u32 at offset 4 is the
//! device/channel id (console index, 0 for the primary device — NOT a
//! revision; revisions travel in the PCI revision byte at the caller),
//! offset 20 holds the current mode *index* into the modes array, and
//! `modes_offset` (offset 24) points at `QXLModes { n_modes,
//! QXLMode modes[] }` with 32-byte packed entries. Mode `id` fields are
//! producer table indices and may have gaps (VRAM-size filtering), so
//! the current mode resolves by array index, never by id. This stage
//! parses and validates the mode list fail-closed; mapping the ROM BAR
//! or setting a QXL mode is a later live stage and is not claimed here.
//!
//! No mode from this list may be driven until a live stage applies it
//! and readback proves the scanout, mirroring the display catalog's
//! proof rules. The `x_mili`/`y_mili` fields are physical sizes
//! (producer: pixel pitch in mm truncated to integer mm), not refresh
//! rates; they are carried as opaque data and never promoted to a
//! verified timing by this parser.

pub const ROM_MAGIC: [u8; 4] = *b"QXRO";
/// Bytes through the `modes_offset` field: the minimum header prefix
/// this parser reads. Producers write the full `sizeof(QXLRom)` there;
/// only the fields this parser consumes are gated here.
pub const ROM_PREFIX_BYTES: usize = 28;
/// QEMU's producer table holds 37 mode groups × 4 variants (16/32bpp ×
/// 2 orientations) = 148 entries before VRAM-size filtering; the
/// default 16 MiB VRAM still enumerates ~120. The storage bound must
/// cover the producer maximum or real ROMs refuse wholesale (proven
/// by exact-head CI: mode_count_excessive at the 64 cap).
pub const MAX_MODES: usize = 160;
pub const MODE_BYTES: usize = 32;

const OFF_ID: usize = 4;
const OFF_MODE: usize = 20;
const OFF_MODES_OFFSET: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QxlRomError {
    TooShort,
    BadMagic,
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
    /// Producer table index; may have gaps. Not a position.
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub bits_per_pixel: u32,
    pub stride_bytes: u32,
    /// Physical width in truncated millimetres (`x_mili` in the ABI).
    pub x_size_mm: u32,
    /// Physical height in truncated millimetres (`y_mili` in the ABI).
    pub y_size_mm: u32,
    pub orientation: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QxlModesInfo {
    /// Device/channel id from ROM offset 4 (console index; 0 = primary).
    pub channel_id: u32,
    /// Index into `modes` of the ROM's current mode (`rom->mode`).
    pub current_mode_index: u32,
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
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    /// The mode the ROM says is current, resolved by array index (the
    /// producer's `rom->mode` is an index, while mode `id`s may gap).
    #[cfg(test)]
    pub fn current_mode(&self) -> Option<QxlModeInfo> {
        self.modes[..self.len]
            .get(self.current_mode_index as usize)
            .copied()
    }
}

const EMPTY_MODE: QxlModeInfo = QxlModeInfo {
    id: 0,
    width: 0,
    height: 0,
    bits_per_pixel: 0,
    stride_bytes: 0,
    x_size_mm: 0,
    y_size_mm: 0,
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
    if rom.len() < ROM_PREFIX_BYTES {
        return Err(QxlRomError::TooShort);
    }
    if rom[..4] != ROM_MAGIC {
        return Err(QxlRomError::BadMagic);
    }
    // Offset 4 is the device/channel id (0 for the primary console),
    // carried opaquely; the PCI revision byte is the caller's concern.
    let channel_id = u32le(rom, OFF_ID);
    let current_mode_index = u32le(rom, OFF_MODE);
    let modes_offset = u32le(rom, OFF_MODES_OFFSET) as usize;
    // The list must start after every header field read here and at a
    // u32 boundary, as the producer's sizeof(QXLRom) offset does.
    if modes_offset < ROM_PREFIX_BYTES || modes_offset % 4 != 0 {
        return Err(QxlRomError::ModesOutOfBounds);
    }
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
    if n_modes == 0 || current_mode_index as usize >= n_modes {
        return Err(QxlRomError::CurrentModeOutOfRange);
    }
    let mut modes = [EMPTY_MODE; MAX_MODES];
    for (index, slot) in modes.iter_mut().take(n_modes).enumerate() {
        let base = modes_end + index * MODE_BYTES;
        let mode = QxlModeInfo {
            id: u32le(rom, base),
            width: u32le(rom, base + 4),
            height: u32le(rom, base + 8),
            bits_per_pixel: u32le(rom, base + 12),
            stride_bytes: u32le(rom, base + 16),
            x_size_mm: u32le(rom, base + 20),
            y_size_mm: u32le(rom, base + 24),
            orientation: u32le(rom, base + 28),
        };
        validate_mode(&mode)?;
        *slot = mode;
    }
    Ok(QxlModesInfo {
        channel_id,
        current_mode_index,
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
    // The producer emits stride == width*bytes-per-pixel exactly; the
    // device rejects primary surfaces whose stride is not 4-aligned.
    // Anything below one packed row, unaligned, or implying a frame
    // larger than 4 GiB framebuffer space is corrupt, not a mode.
    let frame_bytes = u64::from(mode.stride_bytes) * u64::from(mode.height);
    if mode.stride_bytes < minimum_stride
        || mode.stride_bytes % 4 != 0
        || frame_bytes > u64::from(u32::MAX)
    {
        return Err(QxlRomError::BadStride);
    }
    if mode.orientation > 3 {
        return Err(QxlRomError::BadOrientation);
    }
    // Physical-size fields are data, but absurd values indicate a
    // corrupt or misaligned list rather than a real mode (producer
    // values are pixel pitch 0.2936875 mm/px truncated: <= ~2405 mm
    // even replacing the 16384 geometry cap is 4811 mm).
    if mode.x_size_mm > 100_000 || mode.y_size_mm > 100_000 {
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

    fn rom(channel_id: u32, current: u32, modes: &[(u32, u32, u32, u32, u32, u32, u32, u32)]) -> Vec<u8> {
        // Literal ABI offsets (magic@0, id@4, mode@20, modes_offset@24)
        // on purpose: the builder must not reuse the parser's constants,
        // or an offset regression would keep both sides in agreement.
        let modes_offset = 128usize;
        let mut bytes = vec![0u8; modes_offset + 4 + modes.len() * MODE_BYTES];
        bytes[..4].copy_from_slice(&ROM_MAGIC);
        put_u32(&mut bytes, 4, channel_id);
        put_u32(&mut bytes, 20, current);
        put_u32(&mut bytes, 24, modes_offset as u32);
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

    fn good_modes() -> [(u32, u32, u32, u32, u32, u32, u32, u32); 4] {
        [
            // id, x, y, bits, stride, x_mili, y_mili, orientation
            // (size fields: producer's 0.2936875 mm/px truncated)
            (0, 1024, 768, 32, 4096, 300, 225, 0),
            (1, 1920, 1080, 32, 7680, 563, 317, 0),
            (2, 800, 600, 8, 800, 234, 176, 1),
            (3, 1024, 768, 24, 3072, 300, 225, 3),
        ]
    }

    #[test]
    fn valid_rom_enumerates_modes_and_resolves_current_by_index() {
        let info = parse_rom_modes(&rom(0, 1, &good_modes())).unwrap();
        assert_eq!(info.channel_id, 0);
        assert_eq!(info.current_mode_index, 1);
        assert_eq!(info.len(), 4);
        assert!(!info.is_empty());
        let current = info.current_mode().unwrap();
        assert_eq!(
            (current.width, current.height, current.stride_bytes),
            (1920, 1080, 7680),
        );
        assert_eq!(info.modes()[2].bits_per_pixel, 8);
        assert_eq!(info.modes()[2].orientation, 1);
        assert_eq!(info.modes()[3].bits_per_pixel, 24);
        assert_eq!(info.modes()[3].x_size_mm, 300);
    }

    #[test]
    fn current_mode_resolves_by_index_not_by_gapped_id() {
        // Producer filtering (VRAM size) leaves id gaps; rom->mode is
        // the array index. ids [10,20,30], current index 1 -> id 20.
        let gapped = [
            (10, 640, 480, 32, 2560, 187, 140, 0),
            (20, 800, 600, 32, 3200, 234, 176, 0),
            (30, 1024, 768, 32, 4096, 300, 225, 0),
        ];
        let info = parse_rom_modes(&rom(0, 1, &gapped)).unwrap();
        assert_eq!(info.current_mode().unwrap().id, 20);
        // Index 2 is the id-30 entry, never the id-2 interpretation.
        let info = parse_rom_modes(&rom(0, 2, &gapped)).unwrap();
        assert_eq!(info.current_mode().unwrap().id, 30);
    }

    #[test]
    fn channel_id_is_opaque_and_prefix_length_is_the_gate() {
        // Offset 4 is the device/channel id: 0 (primary console) and
        // any other value are carried opaquely, never revision-gated.
        for channel_id in [0, 1, 4, 999, u32::MAX] {
            let info = parse_rom_modes(&rom(channel_id, 0, &good_modes())).unwrap();
            assert_eq!(info.channel_id, channel_id);
        }
        // Below the 28-byte prefix the header fields cannot be read.
        assert_eq!(
            parse_rom_modes(&rom(0, 0, &good_modes())[..27]),
            Err(QxlRomError::TooShort),
        );
        // Exactly at the prefix, a modes list placed right after the
        // fields this parser reads still parses.
        let mut compact = vec![0u8; 28 + 4 + MODE_BYTES];
        compact[..4].copy_from_slice(&ROM_MAGIC);
        put_u32(&mut compact, 4, 0);
        put_u32(&mut compact, 20, 0);
        put_u32(&mut compact, 24, 28);
        put_u32(&mut compact, 28, 1);
        let m0 = good_modes()[0];
        let fields0 = [m0.0, m0.1, m0.2, m0.3, m0.4, m0.5, m0.6, m0.7];
        for (field, value) in fields0.iter().enumerate() {
            put_u32(&mut compact, 32 + field * 4, *value);
        }
        assert!(parse_rom_modes(&compact).is_ok());
    }

    #[test]
    fn bad_magic_and_truncation_refuse() {
        let mut bytes = rom(0, 0, &good_modes());
        bytes[0] = b'X';
        assert_eq!(parse_rom_modes(&bytes), Err(QxlRomError::BadMagic));
        assert_eq!(parse_rom_modes(&rom(0, 0, &good_modes())[..40]),
                   Err(QxlRomError::ModesOutOfBounds));
        assert_eq!(parse_rom_modes(&rom(0, 0, &good_modes())[..27]),
                   Err(QxlRomError::TooShort));
        assert_eq!(parse_rom_modes(&[]), Err(QxlRomError::TooShort));
        assert!(QxlRomError::BadMagic.label() == "bad_magic");
    }

    #[test]
    fn modes_region_bounds_and_count_are_fail_closed() {
        // modes_offset beyond the window.
        let mut bytes = rom(0, 0, &good_modes());
        put_u32(&mut bytes, 24, 10_000);
        assert_eq!(parse_rom_modes(&bytes), Err(QxlRomError::ModesOutOfBounds));
        // modes_offset inside the header fields this parser reads, or
        // unaligned, refuses even though bytes exist there.
        let mut bytes = rom(0, 0, &good_modes());
        put_u32(&mut bytes, 24, 24);
        assert_eq!(parse_rom_modes(&bytes), Err(QxlRomError::ModesOutOfBounds));
        let mut bytes = rom(0, 0, &good_modes());
        put_u32(&mut bytes, 24, 130);
        assert_eq!(parse_rom_modes(&bytes), Err(QxlRomError::ModesOutOfBounds));
        // Declared count runs past the window end.
        let mut bytes = rom(0, 0, &good_modes());
        put_u32(&mut bytes, 128, 5);
        assert_eq!(parse_rom_modes(&bytes), Err(QxlRomError::ModesOutOfBounds));
        // Absurd count refuses before any per-mode work.
        let mut bytes = rom(0, 0, &good_modes());
        put_u32(&mut bytes, 128, (MAX_MODES + 1) as u32);
        assert_eq!(parse_rom_modes(&bytes), Err(QxlRomError::ModeCountExcessive));
        // Offset arithmetic near u32::MAX cannot wrap into the window.
        let mut bytes = rom(0, 0, &good_modes());
        put_u32(&mut bytes, 24, u32::MAX - 1);
        assert_eq!(parse_rom_modes(&bytes), Err(QxlRomError::ModesOutOfBounds));
    }

    #[test]
    fn each_mode_field_is_validated_and_current_must_resolve() {
        let mut modes = good_modes();
        modes[1].1 = 0; // zero width
        assert_eq!(parse_rom_modes(&rom(0, 0, &modes)),
                   Err(QxlRomError::BadModeGeometry));
        let mut modes = good_modes();
        modes[1].2 = 16_385; // oversized height
        assert_eq!(parse_rom_modes(&rom(0, 0, &modes)),
                   Err(QxlRomError::BadModeGeometry));
        let mut modes = good_modes();
        modes[1].3 = 7; // unsupported depth
        assert_eq!(parse_rom_modes(&rom(0, 0, &modes)),
                   Err(QxlRomError::BadBitsPerPixel));
        let mut modes = good_modes();
        modes[1].4 = 1920 * 4 - 4; // stride below one row of pixels
        assert_eq!(parse_rom_modes(&rom(0, 0, &modes)),
                   Err(QxlRomError::BadStride));
        let mut modes = good_modes();
        modes[2].4 = 799; // 8bpp row needs at least width bytes
        assert_eq!(parse_rom_modes(&rom(0, 0, &modes)),
                   Err(QxlRomError::BadStride));
        let mut modes = good_modes();
        modes[0].7 = 4; // orientation enum is 0..=3
        assert_eq!(parse_rom_modes(&rom(0, 0, &modes)),
                   Err(QxlRomError::BadOrientation));
        let mut modes = good_modes();
        modes[1].4 = 1920 * 4 + 2; // stride not 4-aligned (device rejects)
        assert_eq!(parse_rom_modes(&rom(0, 0, &modes)),
                   Err(QxlRomError::BadStride));
        let mut modes = good_modes();
        modes[0].4 = u32::MAX; // stride*height exceeds any framebuffer
        assert_eq!(parse_rom_modes(&rom(0, 0, &modes)),
                   Err(QxlRomError::BadStride));
        let mut modes = good_modes();
        modes[2].5 = 200_000; // absurd physical-size field
        assert_eq!(parse_rom_modes(&rom(0, 0, &modes)),
                   Err(QxlRomError::BadModeGeometry));
        // Current mode index must be one of the enumerated modes.
        assert_eq!(parse_rom_modes(&rom(0, 4, &good_modes())),
                   Err(QxlRomError::CurrentModeOutOfRange));
        assert_eq!(parse_rom_modes(&rom(0, 0, &[])),
                   Err(QxlRomError::CurrentModeOutOfRange));
    }

    #[test]
    fn labels_are_stable() {
        for (error, label) in [
            (QxlRomError::TooShort, "too_short"),
            (QxlRomError::BadMagic, "bad_magic"),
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
