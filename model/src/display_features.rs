//! What a screen says it can do beyond its sizes, from its EDID (ADR-0466):
//! how often it can be refreshed and whether that may vary (VRR), and which
//! high dynamic range it takes (HDR).
//!
//! Unlike `display_edid_cta`, whose list of modes is all or nothing, this
//! reads what it knows and passes over blocks it doesn't: a wrong guess here
//! sets no timing. A damaged block says nothing. What a screen can do is not
//! what is done: it takes a driver whose card sends such a signal, and none
//! here does.

const BLOCK: usize = 128;
/// The most blocks read: the base and three more.
const BLOCKS: usize = 4;
pub const BYTES: usize = BLOCK * BLOCKS;
const HEADER: [u8; 8] = [0, 255, 255, 255, 255, 255, 255, 0];

/// Brightness in thousandths of a candela per square metre.
pub type Millinits = u32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hdr {
    /// SMPTE ST 2084, as HDR10 has it, and hybrid log-gamma.
    pub pq: bool,
    pub hlg: bool,
    /// Its colours reach ITU-R BT.2020's.
    pub wide: bool,
    /// The brightest a small part, and all, of it can be, and the darkest,
    /// where it says so.
    pub peak: Option<Millinits>,
    pub average: Option<Millinits>,
    pub darkest: Option<Millinits>,
}

/// How a refresh rate that varies is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vrr {
    /// HDMI 2.1's own.
    Hdmi,
    /// AMD's FreeSync over HDMI.
    FreeSync,
    /// DisplayPort's Adaptive-Sync: a range without a formula for timings.
    Adaptive,
}

impl Vrr {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Hdmi => "HDMI",
            Self::FreeSync => "FreeSync",
            Self::Adaptive => "Adaptive-Sync",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Features {
    /// The refresh rate of the timing it prefers, in thousandths of a hertz.
    pub refresh: Option<u32>,
    /// Its lowest and highest refresh rates, in hertz.
    pub range: Option<(u16, u16)>,
    /// That range may be used from one picture to the next.
    pub vrr: Option<(Vrr, u16, u16)>,
    pub hdr: Option<Hdr>,
}

/// What a screen's EDID says; none without a sound base block. Blocks that
/// are missing or damaged are passed over.
pub fn read(edid: &[u8]) -> Option<Features> {
    let sound = |block: &&[u8]| block.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)) == 0;
    let base = edid.get(..BLOCK).filter(sound)?;
    if base[..8] != HEADER {
        return None;
    }
    let mut features = Features::default();
    let mut continuous = false;
    for descriptor in base[54..126].chunks_exact(18) {
        match descriptor {
            [0, 0, 0, 0xfd, offsets, least, most, _, _, _, kind, ..] => {
                // Rates above 255 Hz are given less 255.
                let more = |bit: u8| if offsets & bit != 0 { 255 } else { 0 };
                let (least, most) = (u16::from(*least) + if offsets & 3 == 3 { 255 } else { 0 }, u16::from(*most) + more(2));
                if least != 0 && least <= most {
                    features.range = Some((least, most));
                    // "Range limits only", with continuous frequencies.
                    continuous = *kind == 1 && base[24] & 1 != 0 && base[19] >= 4;
                }
            }
            [0, 0, ..] => {}
            timing if features.refresh.is_none() => features.refresh = refresh(timing),
            _ => {}
        }
    }
    let digital_port = base[20] & 0x8f == 0x85;
    if let Some((least, most)) = features.range.filter(|&(least, most)| continuous && digital_port && most > least) {
        features.vrr = Some((Vrr::Adaptive, least, most));
    }
    for block in edid[BLOCK..].chunks_exact(BLOCK).take(usize::from(base[126]).min(BLOCKS - 1)).filter(sound) {
        // CTA-861, whose data blocks came with its third revision.
        if block[0] == 2 && block[1] >= 3 {
            data_blocks(&block[4..usize::from(block[2]).clamp(4, BLOCK - 1)], &mut features);
        }
    }
    Some(features)
}

/// The refresh rate of a detailed timing.
fn refresh(d: &[u8]) -> Option<u32> {
    let twelve = |low: u8, high: u8| u64::from(low) | u64::from(high) << 8;
    let clock = twelve(d[0], d[1]) * 10_000;
    let across = twelve(d[2], d[4] >> 4) + twelve(d[3], d[4] & 15);
    let down = twelve(d[5], d[7] >> 4) + twelve(d[6], d[7] & 15);
    let pixels = across * down;
    if clock == 0 || pixels == 0 || d[17] & 0x80 != 0 {
        return None;
    }
    u32::try_from((clock * 1000 + pixels / 2) / pixels).ok()
}

fn data_blocks(mut rest: &[u8], features: &mut Features) {
    let mut wide = false;
    while let [header, after @ ..] = rest {
        let length = usize::from(header & 31);
        // One that is cut off ends them all.
        let Some((data, next)) = after.split_at_checked(length) else { break };
        rest = next;
        match (header >> 5, data) {
            // Vendors' own, by their identifiers, lowest byte first.
            (3, [0xd8, 0x5d, 0xc4, of_hdmi @ ..]) => {
                if let [_, _, _, _, _, low, most, ..] = of_hdmi {
                    let (least, most) = (u16::from(low & 0x3f), u16::from(*most) | u16::from(low >> 6) << 8);
                    // Without a highest rate it is that of the timing.
                    let most = if most == 0 { features.refresh.map_or(0, |rate| (rate / 1000) as u16) } else { most };
                    if least != 0 && least < most {
                        features.vrr = Some((Vrr::Hdmi, least, most));
                    }
                }
            }
            (3, [0x1a, 0x00, 0x00, _, _, least, most, ..]) => {
                let (least, most) = (u16::from(*least), u16::from(*most));
                if least != 0 && least < most && features.vrr.is_none_or(|(kind, ..)| kind != Vrr::Hdmi) {
                    features.vrr = Some((Vrr::FreeSync, least, most));
                }
            }
            // Colorimetry: BT.2020 as RGB or as either YCC.
            (7, [5, colours, ..]) => wide = colours & 0xe0 != 0,
            (7, [6, curves, _, light @ ..]) => {
                let level = |n: usize| light.get(n).copied().filter(|&code| code != 0);
                let peak = level(0).map(brightness);
                let hdr = Hdr {
                    pq: curves & 4 != 0,
                    hlg: curves & 8 != 0,
                    wide: false,
                    peak,
                    average: level(1).map(brightness),
                    // By the peak and the square of the code in 255ths.
                    darkest: level(2).zip(peak).map(|(code, peak)| {
                        (u64::from(peak) * u64::from(code) * u64::from(code) / (255 * 255 * 100)) as u32
                    }),
                };
                if hdr.pq || hdr.hlg {
                    features.hdr = Some(hdr);
                }
            }
            _ => {}
        }
    }
    if let Some(hdr) = &mut features.hdr {
        hdr.wide |= wide;
    }
}

/// 50 * 2^(code / 32) candelas per square metre, by whole powers and the
/// product of the root's own: without floating point, to a thousandth part.
fn brightness(code: u8) -> Millinits {
    /// 2^(1/32), 2^(2/32), 2^(4/32), 2^(8/32) and 2^(16/32) in 2^-30ths.
    const ROOTS: [u64; 5] = [1_097_253_708, 1_121_280_436, 1_170_923_762, 1_276_901_417, 1_518_500_250];
    let mut value = 50_000u64 << 20;
    for (bit, root) in ROOTS.into_iter().enumerate() {
        if code & 1 << bit != 0 {
            value = (value * (root >> 10)) >> 20;
        }
    }
    ((value << (code >> 5)) + (1 << 19) >> 20) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::vec::Vec;

    /// A sound base block with 2560x1440 at 143.998 Hz and `limits`.
    fn base(extensions: u8, limits: [u8; 18]) -> [u8; BLOCK] {
        let mut b = [0u8; BLOCK];
        b[..8].copy_from_slice(&HEADER);
        (b[18], b[19], b[20], b[24]) = (1, 4, 0xb5, 1);
        // 580.00 MHz, 2560+160 by 1440+41.
        b[54..72].copy_from_slice(&[0x90, 0xe2, 0x00, 0xa0, 0xa0, 0xa0, 0x29, 0x50, 0x30, 0x20, 0x35, 0, 0, 0, 0, 0, 0, 0x1a]);
        b[72..90].copy_from_slice(&limits);
        b[126] = extensions;
        sum(&mut b);
        b
    }

    fn sum(b: &mut [u8; BLOCK]) {
        b[127] = 0;
        b[127] = b.iter().fold(0u8, |s, v| s.wrapping_sub(*v));
    }

    fn cta(data: &[u8]) -> [u8; BLOCK] {
        let mut b = [0u8; BLOCK];
        (b[0], b[1], b[2]) = (2, 3, 4 + data.len() as u8);
        b[4..4 + data.len()].copy_from_slice(data);
        sum(&mut b);
        b
    }

    const LIMITS: [u8; 18] = [0, 0, 0, 0xfd, 0, 48, 144, 30, 222, 60, 1, 10, 32, 32, 32, 32, 32, 32];

    fn with(data: &[u8]) -> Features {
        let mut limits = LIMITS;
        limits[10] = 0;
        let edid: Vec<u8> = [base(1, limits), cta(data)].concat();
        read(&edid).unwrap()
    }

    #[test]
    fn brightness_follows_the_standards_curve() {
        for code in 0..=255u8 {
            let exact = 50_000.0 * 2f64.powf(f64::from(code) / 32.0);
            assert!((f64::from(brightness(code)) - exact).abs() <= exact / 1000.0, "{code}");
        }
    }

    #[test]
    fn a_display_port_screens_range_varies_when_it_says_so() {
        let f = read(&base(0, LIMITS)).unwrap();
        assert_eq!((f.range, f.vrr, f.hdr), (Some((48, 144)), Some((Vrr::Adaptive, 48, 144)), None));
        assert!((143_000..145_000).contains(&f.refresh.unwrap()), "{:?}", f.refresh);
        // Not with a formula's limits, over HDMI, or before EDID 1.4.
        assert_eq!(with(&[]).vrr, None);
        for (at, value) in [(20, 0xb2), (19, 3), (24, 0)] {
            let mut b = base(0, LIMITS);
            b[at] = value;
            sum(&mut b);
            assert_eq!(read(&b).unwrap().vrr, None, "{at}");
        }
        // Up to 360 Hz: the highest less 255.
        let mut limits = LIMITS;
        (limits[4], limits[6]) = (2, 105);
        assert_eq!(read(&base(0, limits)).unwrap().range, Some((48, 360)));
        (limits[4], limits[5]) = (0, 200);
        assert_eq!(read(&base(0, limits)).unwrap().range, None);
    }

    #[test]
    fn hdmi_screens_say_it_in_their_makers_blocks() {
        let forum = |low: u8, high: u8| [3 << 5 | 10, 0xd8, 0x5d, 0xc4, 1, 0x78, 0x80, 0, 0, low, high];
        assert_eq!(with(&forum(48, 120)).vrr, Some((Vrr::Hdmi, 48, 120)));
        assert_eq!(with(&forum(0x40 | 48, 0x68)).vrr, Some((Vrr::Hdmi, 48, 360)));
        assert_eq!(with(&forum(48, 0)).vrr, Some((Vrr::Hdmi, 48, 143)));
        assert_eq!(with(&forum(0, 120)).vrr, None);
        // The shorter block of HDMI 2.0.
        assert_eq!(with(&[3 << 5 | 7, 0xd8, 0x5d, 0xc4, 1, 0x78, 0x80, 0]).vrr, None);
        let amd = [3 << 5 | 8, 0x1a, 0, 0, 1, 1, 40, 100, 0];
        assert_eq!(with(&amd).vrr, Some((Vrr::FreeSync, 40, 100)));
        let both: Vec<u8> = [&forum(48, 120)[..], &amd].concat();
        assert_eq!(with(&both).vrr, Some((Vrr::Hdmi, 48, 120)));
    }

    #[test]
    fn hdr_is_what_the_screen_says_of_its_curves_and_brightness() {
        let hdr = with(&[7 << 5 | 3, 5, 0xc0, 0, 7 << 5 | 6, 6, 0xd, 1, 138, 96, 18]).hdr.unwrap();
        assert!(hdr.pq && hdr.hlg && hdr.wide);
        assert!((990_000..1_000_000).contains(&hdr.peak.unwrap()), "{hdr:?}");
        assert_eq!(hdr.average, Some(400_000));
        assert!((40..60).contains(&hdr.darkest.unwrap()), "{hdr:?}");
        // Only the curves, and no more: nothing is made up.
        let plain = with(&[7 << 5 | 3, 6, 4, 1]).hdr.unwrap();
        assert_eq!(plain, Hdr { pq: true, ..Hdr::default() });
        // An ordinary screen's block names only the ordinary curve.
        assert_eq!(with(&[7 << 5 | 3, 6, 1, 1]).hdr, None);
    }

    #[test]
    fn damage_says_nothing_and_breaks_nothing() {
        assert_eq!(read(&[]), None);
        let good = [base(1, LIMITS), cta(&[7 << 5 | 3, 6, 4, 1])].concat();
        assert!(read(&good).unwrap().hdr.is_some());
        for at in 0..good.len() {
            let mut bad = good.clone();
            bad[at] ^= 0x10;
            match read(&bad) {
                None => assert!(at < BLOCK),
                Some(f) => assert!(at >= BLOCK && f.hdr.is_none(), "{at}"),
            }
        }
        // Any sound blocks at all, cut anywhere.
        let mut seed = 1u32;
        for _ in 0..20_000 {
            let mut some = || {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                (seed >> 16) as u8
            };
            let mut limits = [0u8; 18];
            limits[5..].fill_with(&mut some);
            limits[3] = 0xfd;
            let mut c: [u8; BLOCK] = core::array::from_fn(|_| some());
            (c[0], c[1]) = (2, 3);
            sum(&mut c);
            let edid = [base(some(), limits), c].concat();
            read(&edid);
            read(&edid[..usize::from(some())]);
        }
    }
}
