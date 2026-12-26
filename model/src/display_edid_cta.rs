//! Strict, no-heap EDID 1.x + bounded CTA-861 and DisplayID 1.3 extensions.
//!
//! Fail closed on unknown video identification codes and unparsed block
//! families (including HDMI/vendor, HDR, 4:2:0 and other DisplayID blocks). Never infer
//! a physical refresh rate or write display registers here. Supported VIC
//! modes are explicitly published CTA nominal timings, not measurements.
//! Actual GPU scanout still requires a driver's link/PLL capability check.

use crate::display_edid_base::{self, EdidError, MonitorIdentity};
use crate::display_mode_policy::DisplayMode;

const BLOCK_LEN: usize = 128;
const DTD_LEN: usize = 18;
const CAP: usize = 16;
const EMPTY: DisplayMode = DisplayMode {
    width: 0, height: 0, refresh_millihz: 0,
    pixel_clock_khz: 0, preferred: false, interlaced: false,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FullEdidError {
    WrongLength,
    UnsupportedExtensionCount,
    Base(EdidError),
    InvalidExtensionChecksum,
    UnsupportedExtension,
    UnsupportedCtaRevision,
    InvalidCtaLayout,
    MalformedDataBlock,
    UnsupportedDataBlock,
    UnsupportedVic,
    InvalidDetailedTiming,
    InvalidNativeCount,
    ModeLimit,
    DuplicateExtension,
    InvalidDisplayIdLayout,
    UnsupportedDisplayIdBlock,
    InvalidDisplayIdChecksum,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConnectorModes {
    modes: [DisplayMode; CAP],
    len: usize,
    pub revision: u8,
    pub monitor: MonitorIdentity,
}
impl ConnectorModes {
    pub fn modes(&self) -> &[DisplayMode] { &self.modes[..self.len] }
    pub fn len(&self) -> usize { self.len }
    fn insert(&mut self, mode: DisplayMode) -> Result<(), FullEdidError> {
        for existing in &mut self.modes[..self.len] {
            if existing.same_timing(mode) {
                // Native/preferred metadata can upgrade the same timing.
                existing.preferred |= mode.preferred;
                return Ok(());
            }
        }
        if self.len == CAP { return Err(FullEdidError::ModeLimit); }
        self.modes[self.len] = mode;
        self.len += 1;
        Ok(())
    }
}

fn nominal_vic(vic: u8, preferred: bool) -> Result<DisplayMode, FullEdidError> {
    // Nominal CTA timings verified against upstream DRM CEA mode table.
    // We intentionally implement only well-understood progressive VICs.
    // Unsupported, fractional-rate and pixel-repetition variants are NOT
    // silently fabricated into distinct user-selectable refresh rates.
    let (width,height,clock,htotal,vtotal): (u32,u32,u32,u32,u32) = match vic {
        1 => (640,480,25_175,800,525),     // 59.940 Hz (VIC 1)
        2 => (720,480,27_000,858,525),     // 59.940 Hz (VIC 2)
        4 => (1280,720,74_250,1650,750),   // 60 Hz
        16 => (1920,1080,148_500,2200,1125), // 60 Hz
        17 => (720,576,27_000,864,625),    // 50 Hz (VIC 17)
        19 => (1280,720,74_250,1980,750),  // 50 Hz (VIC 19)
        31 => (1920,1080,148_500,2640,1125), // 50 Hz
        32 => (1920,1080,74_250,2750,1125), // 24 Hz (VIC 32)
        33 => (1920,1080,74_250,2640,1125), // 25 Hz (VIC 33)
        34 => (1920,1080,74_250,2200,1125), // 30 Hz (VIC 34)
        89 => (2560,1080,185_625,3300,1125), // 50 Hz, CTA-861 64:27
        93 => (3840,2160,297_000,5500,2250), // 24 Hz (VIC 93)
        94 => (3840,2160,297_000,5280,2250), // 25 Hz (VIC 94)
        95 => (3840,2160,297_000,4400,2250), // 30 Hz
        96 => (3840,2160,594_000,5280,2250), // 50 Hz
        97 => (3840,2160,594_000,4400,2250), // 60 Hz
        101 => (4096,2160,594_000,5280,2250), // 50 Hz, 256:135
        125 => (5120,2160,742_500,6600,2250), // 50 Hz, 64:27
        _ => return Err(FullEdidError::UnsupportedVic),
    };
    let frame_pixels = u64::from(htotal) * u64::from(vtotal);
    let mhz = (u64::from(clock) * 1_000_000 + frame_pixels/2) / frame_pixels;
    Ok(DisplayMode {
        width,height,refresh_millihz:mhz as u32,
        pixel_clock_khz:clock,preferred,interlaced:false,
    })
}

fn parse_cta(block: &[u8], modes: &mut ConnectorModes) -> Result<(), FullEdidError> {
    if block.len()!=BLOCK_LEN { return Err(FullEdidError::WrongLength); }
    if block.iter().fold(0u8, |sum,byte|sum.wrapping_add(*byte))!=0 {
        return Err(FullEdidError::InvalidExtensionChecksum);
    }
    if block[0]!=0x02 { return Err(FullEdidError::UnsupportedExtension); }
    if block[1]!=3 { return Err(FullEdidError::UnsupportedCtaRevision); }
    let dtd_offset = usize::from(block[2]);
    let native_dtds = block[3]&0x0f;
    if dtd_offset==0 {
        if native_dtds!=0 || block[4..127].iter().any(|b|*b!=0) {
            return Err(FullEdidError::InvalidCtaLayout);
        }
        return Ok(());
    }
    if !(4..=127).contains(&dtd_offset) {
        return Err(FullEdidError::InvalidCtaLayout);
    }
    let mut cursor=4usize;
    while cursor < dtd_offset {
        let header=block[cursor];
        cursor+=1;
        let tag=header>>5;
        let count=usize::from(header&0x1f);
        if cursor+count>dtd_offset {
            return Err(FullEdidError::MalformedDataBlock);
        }
        match tag {
            2 => {
                if count==0 { return Err(FullEdidError::MalformedDataBlock); }
                // CTA Video Data Block, with narrow canonical VIC support.
                for raw in &block[cursor..cursor+count] {
                    if *raw==0 { return Err(FullEdidError::UnsupportedVic); }
                    // Bit 7 is "native" for classic VICs 1..64 only.
                    // Reject newer/ambiguous high-byte encodings entirely.
                    let (vic, native) = if *raw>127 {
                        let low=*raw&0x7f;
                        if low==0 || low>64 {
                            return Err(FullEdidError::UnsupportedVic);
                        }
                        (low,true)
                    } else { (*raw,false) };
                    modes.insert(nominal_vic(vic,native)?)?;
                }
            }
            1 => {
                // Each short audio descriptor occupies three bytes.
                if count==0 || count%3!=0 {
                    return Err(FullEdidError::MalformedDataBlock);
                }
            }
            4 => {
                // Speaker allocation has exactly three payload bytes.
                if count!=3 { return Err(FullEdidError::MalformedDataBlock); }
            }
            // Vendor video modes, extended YCbCr/HDR/video descriptors, etc.
            // are deliberately unparsed, so do not trust a partial mode list.
            _ => return Err(FullEdidError::UnsupportedDataBlock),
        }
        cursor+=count;
    }
    let mut native_seen=0u8;
    let mut dummy_seen=false;
    let mut dtd_cursor=dtd_offset;
    while dtd_cursor+DTD_LEN<=127 {
        let item=&block[dtd_cursor..dtd_cursor+DTD_LEN];
        if item.iter().all(|b|*b==0) {
            // CTA padding must be entirely zero, including any later slots.
            break;
        }
        // QEMU emits EDID dummy descriptors (type 0x10) in unused CTA
        // descriptor slots. Accept only the canonical all-zero payload,
        // never arbitrary zero-clock records or a timing after padding.
        // Source: QEMU hw/display/edid-generate.c, edid_desc_dummy.
        if item[3]==0x10 && item.iter().enumerate().all(|(i,b)|i==3 || *b==0) {
            dummy_seen=true;
            dtd_cursor+=DTD_LEN;
            continue;
        }
        if dummy_seen { return Err(FullEdidError::InvalidCtaLayout); }
        let mut mode=display_edid_base::detailed_timing(item)
            .map_err(|_|FullEdidError::InvalidDetailedTiming)?
            .ok_or(FullEdidError::InvalidDetailedTiming)?;
        mode.preferred=native_seen<native_dtds;
        native_seen+=1;
        modes.insert(mode)?;
        dtd_cursor+=DTD_LEN;
    }
    if block[dtd_cursor..127].iter().any(|b|*b!=0) {
        return Err(FullEdidError::InvalidCtaLayout);
    }
    if native_dtds>native_seen { return Err(FullEdidError::InvalidNativeCount); }
    Ok(())
}

/// Decode a standalone DisplayID 1.3 Type I detailed progressive timing.
/// Type I uses stored-minus-one fields, a 24-bit 10 kHz clock, and 16-bit
/// active/blanking counts. Sync offsets have a separate polarity bit.
/// References: DisplayID 1.3 Type I; Linux DRM drm_mode_displayid_detailed.
/// Do not accept interlaced/stereo or reserved timing flag combinations.
fn displayid_type1(t: &[u8]) -> Result<DisplayMode, FullEdidError> {
    if t.len() != 20 || t[3] & 0x70 != 0 || t[3] & 0x0f > 8 {
        return Err(FullEdidError::InvalidDetailedTiming);
    }
    let field = |at: usize| u32::from(u16::from_le_bytes([t[at], t[at + 1]]));
    let clock = (u32::from(t[0]) | u32::from(t[1]) << 8 | u32::from(t[2]) << 16) + 1;
    let (w, hb, hfront, hs) = (field(4) + 1, field(6) + 1,
        (field(8) & 0x7fff) + 1, field(10) + 1);
    let (h, vb, vfront, vs) = (field(12) + 1, field(14) + 1,
        (field(16) & 0x7fff) + 1, field(18) + 1);
    let (htotal, vtotal) = (w + hb, h + vb);
    if w > 8192 || h > 8192 || htotal > 16384 || vtotal > 16384
        || hfront + hs > hb || vfront + vs > vb {
        return Err(FullEdidError::InvalidDetailedTiming);
    }
    let pixels = u64::from(htotal) * u64::from(vtotal);
    let pixel_clock_khz = clock * 10;
    let refresh_millihz = u32::try_from(
        (u64::from(pixel_clock_khz) * 1_000_000 + pixels / 2) / pixels
    ).map_err(|_| FullEdidError::InvalidDetailedTiming)?;
    if refresh_millihz == 0 { return Err(FullEdidError::InvalidDetailedTiming); }
    Ok(DisplayMode { width: w, height: h, refresh_millihz, pixel_clock_khz,
        preferred: t[3] & 0x80 != 0, interlaced: false })
}

/// Only DisplayID 1.3 standalone display, zero continuation sections and
/// revision-0 Type I blocks. Both the outer EDID checksum and the DisplayID
/// section checksum are mandatory. Unparsed blocks are not silently ignored.
fn parse_displayid(block: &[u8], modes: &mut ConnectorModes) -> Result<(), FullEdidError> {
    if block.len() != BLOCK_LEN { return Err(FullEdidError::WrongLength); }
    if block.iter().fold(0u8, |sum, b| sum.wrapping_add(*b)) != 0 {
        return Err(FullEdidError::InvalidExtensionChecksum);
    }
    if block[0] != 0x70 || block[1] != 0x13 || block[3] != 3 || block[4] != 0 {
        return Err(FullEdidError::UnsupportedExtension);
    }
    let end = 5 + usize::from(block[2]); // inner checksum byte
    if !(28..=126).contains(&end) || block[end + 1..127].iter().any(|b| *b != 0) {
        return Err(FullEdidError::InvalidDisplayIdLayout);
    }
    if block[1..=end].iter().fold(0u8, |sum, b| sum.wrapping_add(*b)) != 0 {
        return Err(FullEdidError::InvalidDisplayIdChecksum);
    }
    let mut cursor = 5;
    while cursor < end {
        if end - cursor < 3 { return Err(FullEdidError::InvalidDisplayIdLayout); }
        let (tag, revision, size) = (block[cursor], block[cursor + 1], usize::from(block[cursor + 2]));
        cursor += 3;
        if tag != 3 || revision != 0 { return Err(FullEdidError::UnsupportedDisplayIdBlock); }
        if size == 0 || size % 20 != 0 || size > end - cursor {
            return Err(FullEdidError::InvalidDisplayIdLayout);
        }
        for timing in block[cursor..cursor + size].chunks_exact(20) {
            modes.insert(displayid_type1(timing)?)?;
        }
        cursor += size;
    }
    Ok(())
}

/// Accept a complete checksummed EDID with at most one CTA revision-3
/// extension and one supported DisplayID 1.3 section, in either order.
/// This is a pure parser: GPU timing evidence remains independently required.
pub fn parse_complete(edid: &[u8]) -> Result<ConnectorModes,FullEdidError> {
    if edid.len()<BLOCK_LEN || edid.len()%BLOCK_LEN!=0 {
        return Err(FullEdidError::WrongLength);
    }
    let extensions=usize::from(edid[126]);
    if extensions>2 { return Err(FullEdidError::UnsupportedExtensionCount); }
    if edid.len()!=(extensions+1)*BLOCK_LEN {
        return Err(FullEdidError::WrongLength);
    }
    let base=display_edid_base::parse_base_with_checked_extensions(&edid[..BLOCK_LEN])
        .map_err(FullEdidError::Base)?;
    let mut result=ConnectorModes {
        modes:[EMPTY;CAP],len:0,revision:base.revision,monitor:base.monitor,
    };
    for mode in base.modes() { result.insert(*mode)?; }
    let (mut cta, mut did) = (false, false);
    for block in edid[BLOCK_LEN..].chunks_exact(BLOCK_LEN) {
        match block[0] {
            0x02 if !cta => { parse_cta(block, &mut result)?; cta = true; }
            0x70 if !did => { parse_displayid(block, &mut result)?; did = true; }
            0x02 | 0x70 => return Err(FullEdidError::DuplicateExtension),
            _ => return Err(FullEdidError::UnsupportedExtension),
        }
    }
    if base.is_empty() && !did {
        return Err(FullEdidError::Base(EdidError::MissingDetailedTiming));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display_mode_policy::{
        choose, ModeError, PipelineLimits, RefreshChoice, ResolutionChoice, UserChoice,
    };

    #[test]
    fn qemu_generated_cta_vics_use_official_exact_pixel_timings() {
        // QEMU's EDID generator enumerates these 50 Hz DTA timings.
        // Values are from upstream Linux DRM edid_cea_modes_1, not guessed.
        for (vic,w,h,clock) in [
            (89,2560,1080,185_625),
            (96,3840,2160,594_000),
            (101,4096,2160,594_000),
            (125,5120,2160,742_500),
        ] {
            let m=nominal_vic(vic,false).unwrap();
            assert_eq!((m.width,m.height,m.pixel_clock_khz,m.refresh_millihz),
                       (w,h,clock,50_000));
        }
        assert_eq!(nominal_vic(127,false),Err(FullEdidError::UnsupportedVic));
    }
    #[test]
    fn expanded_progressive_vics_have_exact_nominal_timings() {
        // CTA-861 nominal timings; every clock/total quotient yields the
        // exact millihertz shown (VIC 2 rounds 59940.06 down to 59940),
        // cross-checking the published totals' quotient.
        for (vic,w,h,clock,mhz) in [
            (2,720,480,27_000,59_940),
            (17,720,576,27_000,50_000),
            (19,1280,720,74_250,50_000),
            (32,1920,1080,74_250,24_000),
            (33,1920,1080,74_250,25_000),
            (34,1920,1080,74_250,30_000),
            (93,3840,2160,297_000,24_000),
            (94,3840,2160,297_000,25_000),
        ] {
            let m=nominal_vic(vic,false).unwrap();
            assert_eq!((m.width,m.height,m.pixel_clock_khz,m.refresh_millihz),
                       (w,h,clock,mhz),"VIC {vic}");
            assert!(!m.interlaced);
        }
        // Near-miss codes stay unsupported rather than approximated:
        // VIC 20 is interlaced 1080i50, VIC 118 (2160p120-class) is not
        // in the deliberately small published subset.
        for vic in [20,118] {
            assert_eq!(nominal_vic(vic,false),Err(FullEdidError::UnsupportedVic));
        }
    }
    #[test]
    fn expanded_vics_parse_and_manual_refresh_override_stays_exact() {
        let mut c=[0u8;128];
        c[0]=2;c[1]=3;c[2]=10;
        c[4]=0x45; // Five short video descriptors.
        c[5..10].copy_from_slice(&[19,32,33,93,94]);
        checksum(&mut c);
        let r=parse_complete(&joined(base(),c)).unwrap();
        assert_eq!(r.len(),6); // base 1080p60 DTD + 5 CTA modes
        // 1080p24 is selectable only at its exact 24_000 mHz; asking for
        // the base DTD's 60 Hz at 1080p still resolves to the DTD mode.
        let p24=choose(r.modes(),gpu(),UserChoice{
            resolution:ResolutionChoice::Exact{width:1920,height:1080},
            refresh:RefreshChoice::ExactMilliHz(24_000),
        }).unwrap();
        assert_eq!((p24.refresh_millihz,p24.pixel_clock_khz),(24_000,74_250));
        let p60=choose(r.modes(),gpu(),UserChoice{
            resolution:ResolutionChoice::Exact{width:1920,height:1080},
            refresh:RefreshChoice::ExactMilliHz(60_000),
        }).unwrap();
        assert_eq!(p60.pixel_clock_khz,148_500);
        assert_eq!(choose(r.modes(),gpu(),UserChoice{
            resolution:ResolutionChoice::Exact{width:3840,height:2160},
            refresh:RefreshChoice::ExactMilliHz(25_000),
        }).unwrap().refresh_millihz,25_000);
        assert_eq!(choose(r.modes(),gpu(),UserChoice{
            resolution:ResolutionChoice::Exact{width:3840,height:2160},
            refresh:RefreshChoice::ExactMilliHz(24_001),
        }),Err(ModeError::UnsupportedSelection));
    }
    #[test]
    fn all_qemu_generated_cta_modes_are_bounded_and_parseable() {
        let mut c=[0u8;128];
        c[0]=2;c[1]=3;c[2]=11;
        c[4]=0x46; // Six real video identification codes.
        c[5..11].copy_from_slice(&[125,101,96,89,31,97]);
        checksum(&mut c);
        let out=parse_complete(&joined(base(),c)).unwrap();
        assert_eq!(out.len(),7); // 1 base preferred + 6 distinct CTA modes
        assert!(out.modes().iter().any(|m|m.width==5120 && m.height==2160 &&
                                   m.refresh_millihz==50_000));
        assert!(out.modes().iter().any(|m|m.width==3840 && m.height==2160 &&
                                   m.refresh_millihz==60_000));
    }

    fn checksum(e: &mut [u8]) {
        e[127]=0;
        let sum=e.iter().fold(0u8,|acc,b|acc.wrapping_add(*b));
        e[127]=0u8.wrapping_sub(sum);
    }
    fn base() -> [u8;128] {
        let mut b=[0u8;128];
        b[..8].copy_from_slice(&[0,255,255,255,255,255,255,0]);
        b[18]=1;b[19]=4;b[24]=2;b[126]=1;
        // A real-layout 148.5 MHz 1920x1080@60 DTD.
        b[54..62].copy_from_slice(&[2,58,128,24,113,56,45,64]);
        checksum(&mut b);b
    }
    fn extension() -> [u8;128] {
        let mut c=[0u8;128];
        c[0]=2;c[1]=3;c[2]=7;
        c[4]=0x42;c[5]=16;c[6]=97;
        checksum(&mut c);c
    }
    fn joined(b:[u8;128],c:[u8;128])->[u8;256] {
        let mut both=[0u8;256];
        both[..128].copy_from_slice(&b);
        both[128..].copy_from_slice(&c);
        both
    }
    fn did_checksum(d: &mut [u8; 128]) {
        let end = 5 + usize::from(d[2]);
        if end < 127 {
            d[end] = 0u8.wrapping_sub(d[1..end].iter().fold(0u8, |sum, b| sum.wrapping_add(*b)));
        }
        checksum(d);
    }
    fn did(w: u16, h: u16, hb: u16, vb: u16, clock_khz: u32) -> [u8;128] {
        let mut d = [0;128];
        d[..8].copy_from_slice(&[0x70, 0x13, 23, 3, 0, 3, 0, 20]);
        let t = &mut d[8..28];
        t[..3].copy_from_slice(&(clock_khz / 10 - 1).to_le_bytes()[..3]);
        t[3] = 0x88;
        for (i, val) in [w, hb, 8, 8, h, vb, 2, 2].into_iter().enumerate() {
            t[4+i*2..6+i*2].copy_from_slice(&(val - 1).to_le_bytes());
        }
        did_checksum(&mut d);
        d
    }
    fn large_edid(cta: [u8;128], displayid: [u8;128]) -> [u8;384] {
        let mut b = base();
        b[54..126].fill(0); // no DTD where the resolution/clock won't fit
        b[126] = 2;
        checksum(&mut b);
        let mut e = [0;384];
        e[..128].copy_from_slice(&b);
        e[128..256].copy_from_slice(&cta);
        e[256..].copy_from_slice(&displayid);
        e
    }
    #[test]
    fn displayid_supplies_high_resolution_without_a_base_dtd() {
        for (w,h,hb,vb,clock) in [(3840,2160,560,90,594_000),(7680,4320,320,180,2_160_000)] {
            let d = did(w,h,hb,vb,clock);
            let bytes = large_edid(extension(),d);
            let parsed = parse_complete(&bytes).unwrap();
            let mode = parsed.modes().iter().find(|m| m.preferred).unwrap();
            assert_eq!((mode.width, mode.height, mode.pixel_clock_khz, mode.refresh_millihz),
                (u32::from(w),u32::from(h),clock,60_000));
            let swapped = parse_complete(&large_edid(d,extension())).unwrap();
            assert_eq!(swapped.len(), parsed.len());
            assert!(parsed.modes().iter().all(|m| swapped.modes().contains(m)));
        }
    }
    #[test]
    fn displayid_checksums_and_all_boundaries_fail_closed() {
        let good = did(7680,4320,320,180,2_160_000);
        let mut d = good;
        d[12] ^= 1;
        assert_eq!(parse_complete(&large_edid(extension(),d)), Err(FullEdidError::InvalidExtensionChecksum));
        checksum(&mut d);
        assert_eq!(parse_complete(&large_edid(extension(),d)), Err(FullEdidError::InvalidDisplayIdChecksum));
        for (offset, value, error) in [
            (2, 127, FullEdidError::InvalidDisplayIdLayout),
            (4, 1, FullEdidError::UnsupportedExtension),
            (5, 4, FullEdidError::UnsupportedDisplayIdBlock),
            (6, 1, FullEdidError::UnsupportedDisplayIdBlock),
            (7, 21, FullEdidError::InvalidDisplayIdLayout),
            (11, 0x98, FullEdidError::InvalidDetailedTiming),
            (12, 255, FullEdidError::InvalidDetailedTiming),
        ] {
            let mut d = good;
            d[offset] = value;
            // Make the width case explicitly exceed the active bound.
            if offset == 12 { d[13] = 0xff; }
            did_checksum(&mut d);
            assert_eq!(parse_complete(&large_edid(extension(),d)), Err(error), "offset {offset}");
        }
        let mut d = good; d[29] = 1; checksum(&mut d);
        assert_eq!(parse_complete(&large_edid(extension(),d)), Err(FullEdidError::InvalidDisplayIdLayout));
        assert_eq!(parse_complete(&large_edid(extension(),extension())), Err(FullEdidError::DuplicateExtension));
        assert_eq!(parse_complete(&large_edid(good,good)), Err(FullEdidError::DuplicateExtension));
        let mut e = large_edid(extension(),good);
        e[126] = 1; checksum(&mut e[..128]);
        assert_eq!(parse_complete(&e[..256]), Err(FullEdidError::Base(EdidError::MissingDetailedTiming)));
    }
    fn gpu()->PipelineLimits {
        PipelineLimits {
            max_width:3840,max_height:2160,max_pixel_clock_khz:600_000,
            max_refresh_millihz:144_000,supports_interlaced:false,
        }
    }
    #[test]
    fn cta_vic16_and_97_are_verified_distinct_modes() {
        let result=parse_complete(&joined(base(),extension())).unwrap();
        assert_eq!(result.len(),2); // base 1080p60 == VIC16
        assert_eq!(result.modes()[0].refresh_millihz,60_000);
        assert_eq!((result.modes()[1].width,result.modes()[1].height,
                    result.modes()[1].refresh_millihz,result.modes()[1].pixel_clock_khz),
                   (3840,2160,60_000,594_000));
        assert!(result.modes()[0].preferred);
        assert_eq!(choose(result.modes(),gpu(),UserChoice{
            resolution:ResolutionChoice::Exact{width:3840,height:2160},
            refresh:RefreshChoice::ExactMilliHz(60_000),
        }),Ok(result.modes()[1]));
        assert_eq!(choose(result.modes(),gpu(),UserChoice{
            resolution:ResolutionChoice::Exact{width:3840,height:2160},
            refresh:RefreshChoice::ExactMilliHz(120_000),
        }),Err(ModeError::UnsupportedSelection));
    }
    #[test]
    fn no_extension_is_still_supported_without_fabricated_modes() {
        let mut b=base();b[126]=0;checksum(&mut b);
        assert_eq!(parse_complete(&b).unwrap().len(),1);
    }
    #[test]
    fn native_svd_upgrades_matching_base_dtd() {
        let mut c=extension();c[5]=0x90;checksum(&mut c);
        let mut b=base();b[19]=3;b[24]=0;checksum(&mut b);
        let r=parse_complete(&joined(b,c)).unwrap();
        assert_eq!(r.len(),2);
        assert!(r.modes()[0].preferred);
    }
    #[test]
    fn nominal_vic1_is_59940_millihz_not_fake_60000() {
        let mut c=extension();c[5]=1;c[6]=31;checksum(&mut c);
        let r=parse_complete(&joined(base(),c)).unwrap();
        assert_eq!(r.len(),3);
        assert_eq!(r.modes()[1].refresh_millihz,59_940);
        assert_eq!(r.modes()[2].refresh_millihz,50_000);
    }
    #[test]
    fn vic_4k30_supported_independently_of_4k60() {
        let mut c=extension();c[5]=95;c[6]=97;checksum(&mut c);
        let r=parse_complete(&joined(base(),c)).unwrap();
        assert_eq!(r.len(),3);
        assert_eq!(r.modes()[1].refresh_millihz,30_000);
        assert_eq!(r.modes()[2].refresh_millihz,60_000);
    }
    #[test]
    fn cta_native_dtd_is_parsed_with_exact_clock() {
        let mut c=extension();
        c[2]=4;c[3]=1;c[4..7].fill(0);
        // 497.76 MHz, 2560x1440, total 2720x1525 => 120 Hz.
        c[4..12].copy_from_slice(&[112,194,0,160,160,160,85,80]);
        checksum(&mut c);
        let r=parse_complete(&joined(base(),c)).unwrap();
        assert_eq!(r.len(),2);
        assert_eq!(r.modes()[1].refresh_millihz,120_000);
        assert!(r.modes()[1].preferred);
    }
    #[test]
    fn duplicate_cta_dtd_does_not_create_fake_duplicate() {
        let mut c=extension();c[2]=4;c[4..7].fill(0);
        c[4..12].copy_from_slice(&base()[54..62]);
        checksum(&mut c);
        assert_eq!(parse_complete(&joined(base(),c)).unwrap().len(),1);
    }
    #[test]
    fn reject_checksum_mismatch_in_either_block() {
        let mut b=base();b[40]^=1;
        assert_eq!(parse_complete(&joined(b,extension())),
                   Err(FullEdidError::Base(EdidError::InvalidChecksum)));
        let mut c=extension();c[6]^=1;
        assert_eq!(parse_complete(&joined(base(),c)),
                   Err(FullEdidError::InvalidExtensionChecksum));
    }
    #[test]
    fn reject_missing_or_surplus_extension_bytes() {
        assert_eq!(parse_complete(&base()),Err(FullEdidError::WrongLength));
        let mut b=base();b[126]=0;checksum(&mut b);
        assert_eq!(parse_complete(&joined(b,extension())),Err(FullEdidError::WrongLength));
        assert_eq!(parse_complete(&joined(base(),extension())[..255]),
                   Err(FullEdidError::WrongLength));
    }
    #[test]
    fn reject_more_than_two_extensions_even_with_valid_checksums() {
        let mut b=base();b[126]=3;checksum(&mut b);
        assert_eq!(parse_complete(&joined(b,extension())),
                   Err(FullEdidError::UnsupportedExtensionCount));
    }
    #[test]
    fn reject_displayid_and_wrong_cta_version() {
        let mut c=extension();c[0]=0x70;checksum(&mut c);
        assert_eq!(parse_complete(&joined(base(),c)),
                   Err(FullEdidError::UnsupportedExtension));
        let mut c=extension();c[1]=2;checksum(&mut c);
        assert_eq!(parse_complete(&joined(base(),c)),
                   Err(FullEdidError::UnsupportedCtaRevision));
    }
    #[test]
    fn reject_unparsed_vendor_and_extended_video_blocks() {
        let mut c=extension();c[4]=0x62;checksum(&mut c);
        assert_eq!(parse_complete(&joined(base(),c)),
                   Err(FullEdidError::UnsupportedDataBlock));
        let mut c=extension();c[4]=0xe2;checksum(&mut c);
        assert_eq!(parse_complete(&joined(base(),c)),
                   Err(FullEdidError::UnsupportedDataBlock));
    }
    #[test]
    fn reject_unknown_or_reserved_vic_even_if_other_vic_is_valid() {
        let mut c=extension();c[6]=0;checksum(&mut c);
        assert_eq!(parse_complete(&joined(base(),c)),
                   Err(FullEdidError::UnsupportedVic));
        let mut c=extension();c[6]=120;checksum(&mut c);
        assert_eq!(parse_complete(&joined(base(),c)),
                   Err(FullEdidError::UnsupportedVic));
        let mut c=extension();c[6]=0xff;checksum(&mut c);
        assert_eq!(parse_complete(&joined(base(),c)),
                   Err(FullEdidError::UnsupportedVic));
    }
    #[test]
    fn reject_out_of_bounds_data_block_and_offset() {
        let mut c=extension();c[4]=0x44;checksum(&mut c);
        assert_eq!(parse_complete(&joined(base(),c)),
                   Err(FullEdidError::MalformedDataBlock));
        let mut c=extension();c[2]=3;checksum(&mut c);
        assert_eq!(parse_complete(&joined(base(),c)),
                   Err(FullEdidError::InvalidCtaLayout));
    }
    #[test]
    fn accept_non_video_audio_and_speaker_data_blocks() {
        let mut c=extension();
        c[2]=12;c[4]=0x23;c[5]=1;c[6]=2;c[7]=3;c[8]=0x83;c[9]=0;c[10]=0;c[11]=0;
        checksum(&mut c);
        assert_eq!(parse_complete(&joined(base(),c)).unwrap().len(),1);
    }
    #[test]
    fn reject_empty_video_and_malformed_audio_or_speaker_lengths() {
        for (tag,count) in [(2u8,0u8),(1,0),(1,1),(1,2),(1,4),(4,0),(4,1),(4,2),(4,4)] {
            let mut c=[0u8;128];
            c[0]=2;c[1]=3;c[2]=5+count;c[4]=(tag<<5)|count;
            checksum(&mut c);
            assert_eq!(parse_complete(&joined(base(),c)),
                       Err(FullEdidError::MalformedDataBlock));
        }
    }
    #[test]
    fn canonical_qemu_dummy_descriptors_do_not_add_modes() {
        let mut c=[0u8;128];
        c[0]=2;c[1]=3;c[2]=11;
        c[4]=0x46;c[5..11].copy_from_slice(&[125,101,96,89,31,97]);
        for offset in (11..=109).step_by(DTD_LEN) { c[offset+3]=0x10; }
        checksum(&mut c);
        let modes=parse_complete(&joined(base(),c)).unwrap();
        assert_eq!(modes.len(),7);
        assert_eq!(modes.modes().iter().filter(|m|m.preferred).count(),1);
        // Dummy descriptors must never satisfy the native-DTD count.
        c[3]=1;checksum(&mut c);
        assert_eq!(parse_complete(&joined(base(),c)),
                   Err(FullEdidError::InvalidNativeCount));
    }
    #[test]
    fn reject_malformed_dummy_and_timing_after_dummy() {
        let mut c=extension();c[10]=0x10;c[12]=1;checksum(&mut c);
        assert_eq!(parse_complete(&joined(base(),c)),
                   Err(FullEdidError::InvalidDetailedTiming));
        let mut c=extension();c[10]=0x10;
        c[25..33].copy_from_slice(&base()[54..62]);checksum(&mut c);
        assert_eq!(parse_complete(&joined(base(),c)),
                   Err(FullEdidError::InvalidCtaLayout));
        let mut c=extension();c[28]=0x10;checksum(&mut c);
        assert_eq!(parse_complete(&joined(base(),c)),
                   Err(FullEdidError::InvalidCtaLayout));
    }
    #[test]
    fn reject_nonzero_zero_clock_cta_record() {
        let mut c=extension();c[7+3]=0xfc;checksum(&mut c);
        assert_eq!(parse_complete(&joined(base(),c)),
                   Err(FullEdidError::InvalidDetailedTiming));
    }
    #[test]
    fn reject_dtd_after_zero_padding_slot() {
        let mut c=extension();
        c[25..33].copy_from_slice(&base()[54..62]);
        checksum(&mut c);
        assert_eq!(parse_complete(&joined(base(),c)),
                   Err(FullEdidError::InvalidCtaLayout));
    }
    #[test]
    fn reject_non_zero_dtd_padding_and_invalid_native_count() {
        let mut c=extension();c[126]=1;checksum(&mut c);
        assert_eq!(parse_complete(&joined(base(),c)),
                   Err(FullEdidError::InvalidCtaLayout));
        let mut c=extension();c[3]=1;checksum(&mut c);
        assert_eq!(parse_complete(&joined(base(),c)),
                   Err(FullEdidError::InvalidNativeCount));
    }
    #[test]
    fn no_dtd_offset_accepts_only_empty_video_free_extension() {
        let mut c=extension();c[2]=0;c[4..7].fill(0);checksum(&mut c);
        assert_eq!(parse_complete(&joined(base(),c)).unwrap().len(),1);
        c[4]=1;checksum(&mut c);
        assert_eq!(parse_complete(&joined(base(),c)),
                   Err(FullEdidError::InvalidCtaLayout));
    }
    #[test]
    fn malformed_cta_dtd_rejects_entire_result() {
        let mut c=extension();c[2]=4;c[4..7].fill(0);
        c[4..12].copy_from_slice(&[112,194,0,0,160,160,85,80]);
        checksum(&mut c);
        assert_eq!(parse_complete(&joined(base(),c)),
                   Err(FullEdidError::InvalidDetailedTiming));
    }
}
