//! WolfDesktop display scale policy (P5): picks a UI scale and a form
//! factor from the active mode and the panel's physical size, so the same
//! desktop adapts to a phone, a tablet, a laptop, a monitor or a TV, with a
//! manual override that always wins.
//!
//! Pure and allocation-free: no register I/O. The physical size comes from
//! the EDID the display driver read (VESA E-EDID 1.4: the first detailed
//! timing descriptor in millimetres, else base block bytes 0x15/0x16 in
//! centimetres). A size that is missing, an aspect-ratio-only encoding, or
//! one implying an impossible density is treated as unknown, and the scale
//! then falls back to a conservative resolution rule.
//!
//! Scales are counted in quarters, 4 (1.0x) to 16 (4.0x).

pub const EDID_BYTES: usize = 128;
pub const MIN_QUARTERS: u8 = 4;
pub const MAX_QUARTERS: u8 = 16;
/// The smallest short side, in logical pixels, a measured scale may leave.
pub const MIN_LOGICAL_SHORT: u32 = 320;
/// Densities outside this range (dots per inch) mean a wrong EDID size.
pub const MIN_PLAUSIBLE_DPI: u32 = 40;
pub const MAX_PLAUSIBLE_DPI: u32 = 1200;
/// Panels under this diagonal (hundredths of an inch) are phones.
pub const PHONE_BELOW_CENTI_INCH: u32 = 750;
/// Touch panels under this diagonal are tablets; larger ones are desktops.
pub const TABLET_BELOW_CENTI_INCH: u32 = 1400;
/// Panels from this diagonal up are seen from across a room.
pub const LARGE_FROM_CENTI_INCH: u32 = 3900;

const HEADER: [u8; 8] = [0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00];
const FIRST_DETAILED: usize = 0x36;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    EdidLength,
    EdidHeader,
    EdidChecksum,
    InvalidMode,
    InvalidOverride,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SizeSource {
    DetailedTiming,
    BaseBlock,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhysicalSize {
    pub width_mm: u32,
    pub height_mm: u32,
    pub source: SizeSource,
}

/// The panel size an EDID base block reports, if it reports one.
pub fn physical_size(edid: &[u8]) -> Result<Option<PhysicalSize>, Error> {
    let block = edid.get(..EDID_BYTES).ok_or(Error::EdidLength)?;
    if block[..8] != HEADER {
        return Err(Error::EdidHeader);
    }
    if block.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)) != 0 {
        return Err(Error::EdidChecksum);
    }
    let d = &block[FIRST_DETAILED..FIRST_DETAILED + 18];
    // A zero pixel clock marks a display descriptor, not a timing.
    if d[0] != 0 || d[1] != 0 {
        let width_mm = u32::from(d[12]) | u32::from(d[14] >> 4) << 8;
        let height_mm = u32::from(d[13]) | u32::from(d[14] & 0x0f) << 8;
        if width_mm != 0 && height_mm != 0 {
            return Ok(Some(PhysicalSize {
                width_mm,
                height_mm,
                source: SizeSource::DetailedTiming,
            }));
        }
    }
    // Both zero: unknown or variable (a projector). One zero: the other
    // byte is an aspect ratio, not a size.
    let (width_cm, height_cm) = (block[0x15], block[0x16]);
    if width_cm != 0 && height_cm != 0 {
        return Ok(Some(PhysicalSize {
            width_mm: u32::from(width_cm) * 10,
            height_mm: u32::from(height_cm) * 10,
            source: SizeSource::BaseBlock,
        }));
    }
    Ok(None)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormFactor {
    Phone,
    Tablet,
    Desktop,
    Large,
}

impl FormFactor {
    /// Logical pixels per inch the desktop is designed for on this class,
    /// which folds in the usual viewing distance.
    pub fn reference_dpi(self) -> u32 {
        match self {
            FormFactor::Phone => 160,
            FormFactor::Tablet => 120,
            FormFactor::Desktop => 96,
            FormFactor::Large => 48,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Overrides {
    /// A scale the user chose, in quarters.
    pub quarters: Option<u8>,
    pub form_factor: Option<FormFactor>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Panel {
    pub width_px: u32,
    pub height_px: u32,
    pub size: Option<PhysicalSize>,
    pub touch: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Basis {
    /// From the measured density.
    Measured,
    /// No usable size: from the resolution alone.
    Resolution,
    /// The user's choice.
    Override,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decision {
    pub form_factor: FormFactor,
    pub quarters: u8,
    pub basis: Basis,
    /// Measured density in thousandths of a dot per inch, when plausible.
    pub dpi_milli: Option<u32>,
    pub diagonal_centi_inch: Option<u32>,
    pub logical_width: u32,
    pub logical_height: u32,
    /// The measured scale was lowered to keep the minimum logical size.
    pub limited: bool,
}

fn isqrt(n: u128) -> u128 {
    if n < 2 {
        return n;
    }
    let mut x = 1u128 << (128 - n.leading_zeros()).div_ceil(2);
    loop {
        let y = (x + n / x) / 2;
        if y >= x {
            return x;
        }
        x = y;
    }
}

fn logical(px: u32, quarters: u8) -> u32 {
    px * 4 / u32::from(quarters)
}

/// The scale and form factor for one panel.
pub fn decide(panel: Panel, overrides: Overrides) -> Result<Decision, Error> {
    let (w, h) = (panel.width_px, panel.height_px);
    if w == 0 || h == 0 || w > 1 << 16 || h > 1 << 16 {
        return Err(Error::InvalidMode);
    }
    if overrides
        .quarters
        .is_some_and(|q| !(MIN_QUARTERS..=MAX_QUARTERS).contains(&q))
    {
        return Err(Error::InvalidOverride);
    }
    let measured = panel.size.and_then(|size| {
        // Panel is a public input, not necessarily produced by the EDID parser.
        if size.width_mm == 0 || size.height_mm == 0 {
            return None;
        }
        let mm2 = u128::from(size.width_mm).pow(2) + u128::from(size.height_mm).pow(2);
        let px2 = u128::from(w).pow(2) + u128::from(h).pow(2);
        let dpi_milli = u32::try_from(isqrt(px2 * 25_400u128.pow(2) / mm2)).ok()?;
        if !(MIN_PLAUSIBLE_DPI * 1000..=MAX_PLAUSIBLE_DPI * 1000).contains(&dpi_milli) {
            return None;
        }
        // Hundredths of an inch: mm * 100 / 25.4.
        let diagonal = u32::try_from(isqrt(mm2 * 1_000_000 / 64_516)).ok()?;
        Some((dpi_milli, diagonal))
    });
    let form_factor = overrides.form_factor.unwrap_or(match measured {
        Some((_, diagonal)) if diagonal < PHONE_BELOW_CENTI_INCH => FormFactor::Phone,
        Some((_, diagonal)) if diagonal < TABLET_BELOW_CENTI_INCH && panel.touch => {
            FormFactor::Tablet
        }
        Some((_, diagonal)) if diagonal >= LARGE_FROM_CENTI_INCH => FormFactor::Large,
        _ => FormFactor::Desktop,
    });
    let short = w.min(h);
    let (quarters, basis, limited) = if let Some(q) = overrides.quarters {
        (q, Basis::Override, false)
    } else {
        let (wanted, basis) = match measured {
            Some((dpi_milli, _)) => {
                let reference = form_factor.reference_dpi() * 1000;
                ((dpi_milli * 4 + reference / 2) / reference, Basis::Measured)
            }
            // 1080 lines at 1.0x, 2160 at 2.0x; never below 1.0x.
            None => ((short * 4 + 540) / 1080, Basis::Resolution),
        };
        let wanted = wanted.clamp(u32::from(MIN_QUARTERS), u32::from(MAX_QUARTERS)) as u8;
        let mut q = wanted;
        while q > MIN_QUARTERS && logical(short, q) < MIN_LOGICAL_SHORT {
            q -= 1;
        }
        (q, basis, q != wanted)
    };
    Ok(Decision {
        form_factor,
        quarters,
        basis,
        dpi_milli: measured.map(|(dpi, _)| dpi),
        diagonal_centi_inch: measured.map(|(_, diagonal)| diagonal),
        logical_width: logical(w, quarters),
        logical_height: logical(h, quarters),
        limited,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A base block with a first detailed timing of `clock` (10 kHz units)
    /// and the given sizes, checksum fixed.
    fn edid(clock: u16, detailed_mm: (u32, u32), base_cm: (u8, u8)) -> [u8; EDID_BYTES] {
        let mut e = [0u8; EDID_BYTES];
        e[..8].copy_from_slice(&HEADER);
        e[0x12] = 1;
        e[0x13] = 4;
        e[0x15] = base_cm.0;
        e[0x16] = base_cm.1;
        let d = &mut e[FIRST_DETAILED..FIRST_DETAILED + 18];
        d[..2].copy_from_slice(&clock.to_le_bytes());
        d[12] = detailed_mm.0 as u8;
        d[13] = detailed_mm.1 as u8;
        d[14] = ((detailed_mm.0 >> 8) as u8) << 4 | (detailed_mm.1 >> 8) as u8 & 0x0f;
        let sum = e.iter().fold(0u8, |s, b| s.wrapping_add(*b));
        e[127] = 0u8.wrapping_sub(sum);
        e
    }

    fn panel(w: u32, h: u32, mm: Option<(u32, u32)>, touch: bool) -> Panel {
        Panel {
            width_px: w,
            height_px: h,
            size: mm.map(|(width_mm, height_mm)| PhysicalSize {
                width_mm,
                height_mm,
                source: SizeSource::DetailedTiming,
            }),
            touch,
        }
    }

    fn auto(p: Panel) -> Decision {
        decide(p, Overrides::default()).unwrap()
    }

    #[test]
    fn malformed_public_panel_sizes_fall_back_without_panicking_or_wrapping() {
        for size in [(0, 0), (0, 300), (530, 0), (u32::MAX, u32::MAX), (1, 1)] {
            let decision = auto(panel(65_536, 65_536, Some(size), false));
            assert_eq!(decision, auto(panel(65_536, 65_536, None, false)));
            assert_eq!(decision.basis, Basis::Resolution);
            assert_eq!(decision.dpi_milli, None);
        }
    }

    #[test]
    fn the_size_comes_from_the_detailed_timing_then_the_base_block() {
        let both = edid(14850, (1210, 680), (121, 68));
        let size = physical_size(&both).unwrap().unwrap();
        assert_eq!(
            (size.width_mm, size.height_mm),
            (1210, 680),
            "12-bit mm fields"
        );
        assert_eq!(size.source, SizeSource::DetailedTiming);

        let base_only = edid(14850, (0, 0), (53, 30));
        let size = physical_size(&base_only).unwrap().unwrap();
        assert_eq!(
            (size.width_mm, size.height_mm, size.source),
            (530, 300, SizeSource::BaseBlock)
        );

        // A pixel clock whose low byte is zero is still a timing.
        let high_only = edid(0x0100, (344, 194), (35, 20));
        assert_eq!(physical_size(&high_only).unwrap().unwrap().width_mm, 344);

        // A display descriptor in the first slot carries no size.
        let descriptor = edid(0, (600, 340), (60, 34));
        assert_eq!(
            physical_size(&descriptor).unwrap().unwrap().source,
            SizeSource::BaseBlock
        );

        // Aspect-ratio encoding and the projector case are not sizes.
        assert_eq!(physical_size(&edid(14850, (0, 0), (79, 0))).unwrap(), None);
        assert_eq!(physical_size(&edid(14850, (0, 0), (0, 0))).unwrap(), None);
    }

    #[test]
    fn a_damaged_edid_is_refused() {
        let good = edid(14850, (527, 296), (53, 30));
        assert_eq!(physical_size(&good[..127]), Err(Error::EdidLength));
        for i in 0..8 {
            let mut bad = good;
            bad[i] ^= 0x01;
            bad[127] = bad[127].wrapping_add(if good[i] & 1 == 0 { 0xff } else { 1 });
            assert_eq!(
                physical_size(&bad),
                Err(Error::EdidHeader),
                "header byte {i}"
            );
        }
        for i in 8..EDID_BYTES {
            let mut bad = good;
            bad[i] ^= 0x10;
            assert_eq!(physical_size(&bad), Err(Error::EdidChecksum), "byte {i}");
        }
        // Extension blocks after the base block are not read.
        let mut longer = [0xaau8; 256];
        longer[..EDID_BYTES].copy_from_slice(&good);
        assert!(physical_size(&longer).unwrap().is_some());
    }

    #[test]
    fn phones_of_six_point_two_and_six_point_five_inches_scale_to_two_and_a_half() {
        // 6.2" 1080x2340 (19.5:9) and 6.5" 1080x2400 (20:9) panels.
        for (w, h, mm, inch) in [
            (1080, 2340, (66, 143), 620u32),
            (1080, 2400, (68, 151), 650),
        ] {
            let d = auto(panel(w, h, Some(mm), true));
            assert_eq!(d.form_factor, FormFactor::Phone);
            assert_eq!(d.quarters, 10, "2.5x");
            assert_eq!(d.basis, Basis::Measured);
            assert!(
                d.diagonal_centi_inch.unwrap().abs_diff(inch) <= 2,
                "{:?}",
                d
            );
            assert_eq!(d.logical_width, 432);
            assert_eq!(d.logical_height, h * 4 / 10);
            assert!(!d.limited);
        }
        // The same panel lying landscape is the same phone.
        let d = auto(panel(2340, 1080, Some((143, 66)), true));
        assert_eq!(
            (d.form_factor, d.quarters, d.logical_height),
            (FormFactor::Phone, 10, 432)
        );
    }

    #[test]
    fn monitors_laptops_tablets_and_tvs() {
        // 24" 1080p monitor: ~92 dpi, 1.0x.
        let d = auto(panel(1920, 1080, Some((531, 299)), false));
        assert_eq!((d.form_factor, d.quarters), (FormFactor::Desktop, 4));
        // 27" 4K monitor: ~163 dpi, 1.75x.
        let d = auto(panel(3840, 2160, Some((597, 336)), false));
        assert_eq!(
            (d.form_factor, d.quarters, d.logical_width),
            (FormFactor::Desktop, 7, 2194)
        );
        // 13.3" 2560x1600 laptop without touch: a desktop at 2.25x.
        let d = auto(panel(2560, 1600, Some((287, 180)), false));
        assert_eq!((d.form_factor, d.quarters), (FormFactor::Desktop, 9));
        // The same size with touch is a tablet with a lower reference.
        let d = auto(panel(2560, 1600, Some((287, 180)), true));
        assert_eq!((d.form_factor, d.quarters), (FormFactor::Tablet, 8));
        // 11" 2388x1668 tablet at about 264 dpi: 2.25x.
        let d = auto(panel(2388, 1668, Some((230, 160)), true));
        assert_eq!((d.form_factor, d.quarters), (FormFactor::Tablet, 9));
        // 55" 4K TV seen from the sofa: 1.75x.
        let d = auto(panel(3840, 2160, Some((1210, 680)), false));
        assert_eq!((d.form_factor, d.quarters), (FormFactor::Large, 7));
    }

    #[test]
    fn without_a_believable_size_the_resolution_decides() {
        for (w, h, q) in [
            (1024, 768, 4),
            (1920, 1080, 4),
            (2560, 1440, 5),
            (3840, 2160, 8),
            (7680, 4320, 16),
        ] {
            let d = auto(panel(w, h, None, false));
            assert_eq!(
                (d.form_factor, d.quarters, d.basis),
                (FormFactor::Desktop, q, Basis::Resolution),
                "{w}x{h}"
            );
            assert_eq!((d.dpi_milli, d.diagonal_centi_inch), (None, None));
        }
        // A 1x1 mm "size" (a common EDID placeholder) and a wall-sized one
        // for a small mode are not believed.
        for mm in [(1, 1), (4000, 4000)] {
            let d = auto(panel(1920, 1080, Some(mm), false));
            assert_eq!((d.basis, d.dpi_milli), (Basis::Resolution, None), "{mm:?}");
        }
    }

    #[test]
    fn the_user_override_wins_and_is_checked() {
        let phone = panel(1080, 2340, Some((66, 143)), true);
        let d = decide(
            phone,
            Overrides {
                quarters: Some(12),
                form_factor: None,
            },
        )
        .unwrap();
        assert_eq!(
            (d.quarters, d.basis, d.form_factor, d.logical_width),
            (12, Basis::Override, FormFactor::Phone, 360)
        );
        // Forcing the desktop class on the phone changes the reference; 4.0x
        // would leave 270 logical pixels across, so the scale stops at 3.25x.
        let d = decide(
            phone,
            Overrides {
                quarters: None,
                form_factor: Some(FormFactor::Desktop),
            },
        )
        .unwrap();
        assert_eq!(
            (d.form_factor, d.quarters, d.basis, d.limited),
            (FormFactor::Desktop, 13, Basis::Measured, true)
        );
        // An override may go below the logical minimum: it is the user's call.
        let d = decide(
            panel(1280, 720, None, false),
            Overrides {
                quarters: Some(16),
                form_factor: None,
            },
        )
        .unwrap();
        assert_eq!(
            (d.logical_width, d.logical_height, d.limited),
            (320, 180, false)
        );
        for q in [0, 3, 17, 255] {
            assert_eq!(
                decide(
                    phone,
                    Overrides {
                        quarters: Some(q),
                        form_factor: None
                    }
                ),
                Err(Error::InvalidOverride)
            );
        }
        assert_eq!(
            decide(panel(0, 1080, None, false), Overrides::default()),
            Err(Error::InvalidMode)
        );
        assert_eq!(
            decide(panel(1 << 17, 1080, None, false), Overrides::default()),
            Err(Error::InvalidMode)
        );
    }

    #[test]
    fn a_measured_scale_never_leaves_less_than_the_minimum_logical_size() {
        // A dense 2" 480x640 watch-like panel wants more than it can give.
        let d = auto(panel(480, 640, Some((30, 40)), true));
        assert_eq!(d.form_factor, FormFactor::Phone);
        assert!(d.limited);
        assert_eq!((d.quarters, d.logical_width), (6, 320));

        // Every mode, size and touch flag on a coarse grid stays in range.
        let sides = [240u32, 320, 480, 720, 1080, 1440, 2160, 4320];
        let mms = [20u32, 60, 150, 300, 600, 1500];
        for &w in &sides {
            for &h in &sides {
                for &wm in &mms {
                    for &hm in &mms {
                        for touch in [false, true] {
                            let d = auto(panel(w, h, Some((wm, hm)), touch));
                            assert!((MIN_QUARTERS..=MAX_QUARTERS).contains(&d.quarters));
                            let short = w.min(h);
                            assert!(
                                logical(short, d.quarters) >= MIN_LOGICAL_SHORT.min(short)
                                    || d.quarters == MIN_QUARTERS,
                                "{w}x{h} {wm}x{hm}: {d:?}"
                            );
                            if d.limited {
                                assert!(logical(short, d.quarters + 1) < MIN_LOGICAL_SHORT);
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn integer_square_root_is_exact() {
        for n in (0u128..5000).chain([u64::MAX as u128, (1u128 << 100) + 12345]) {
            let r = isqrt(n);
            assert!(r * r <= n && (r + 1) * (r + 1) > n, "{n}");
        }
    }
}
