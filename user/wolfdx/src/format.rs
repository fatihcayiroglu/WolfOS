//! DXGI's formats: what a texel's bytes mean.

use alloc::vec::Vec;

/// How shaders see it: numbers with a fraction, or whole ones with or without
/// a sign. All of them travel as 32 bits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Seen {
    Float,
    Uint,
    Sint,
    /// The program has to say in a view how it wants to see it.
    Typeless,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Typeless,
    Float,
    Unorm,
    Srgb,
    Snorm,
    Uint,
    Sint,
}

/// How the bits lie.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Layout {
    /// So many channels of so many bits, red first.
    Plain(u8, u8),
    Bgra,
    Bgrx,
    Alpha,
    /// 10, 10, 10 and 2 bits.
    Ten,
    /// Small floating point numbers of 11, 11 and 10 bits.
    Eleven,
    /// Three of nine bits that share an exponent.
    Nine,
    B565,
    B5551,
    B4444,
    /// 24 bits of depth and 8 of stencil; the view has the depth or the stencil.
    Depth24,
    Stencil24,
    /// 32 bits of depth, 8 of stencil, 24 of nothing.
    Depth32,
    Stencil32,
    /// Blocks of 4 by 4: BC1 to BC7.
    Block(u8),
}

fn parts(format: u32) -> Option<(Layout, Kind)> {
    use Kind::*;
    use Layout::*;
    let run = |first: u32, kinds: &[Kind]| kinds.get((format - first) as usize).copied();
    Some(match format {
        1..=4 => (Plain(4, 32), run(1, &[Typeless, Float, Uint, Sint])?),
        5..=8 => (Plain(3, 32), run(5, &[Typeless, Float, Uint, Sint])?),
        9..=14 => (Plain(4, 16), run(9, &[Typeless, Float, Unorm, Uint, Snorm, Sint])?),
        15..=18 => (Plain(2, 32), run(15, &[Typeless, Float, Uint, Sint])?),
        19 => (Depth32, Typeless),
        20 | 21 => (Depth32, Float),
        22 => (Stencil32, Uint),
        23..=25 => (Ten, run(23, &[Typeless, Unorm, Uint])?),
        26 => (Eleven, Float),
        27..=32 => (Plain(4, 8), run(27, &[Typeless, Unorm, Srgb, Uint, Snorm, Sint])?),
        33..=38 => (Plain(2, 16), run(33, &[Typeless, Float, Unorm, Uint, Snorm, Sint])?),
        39..=43 => (Plain(1, 32), run(39, &[Typeless, Float, Float, Uint, Sint])?),
        44 => (Depth24, Typeless),
        45 | 46 => (Depth24, Unorm),
        47 => (Stencil24, Uint),
        48..=52 => (Plain(2, 8), run(48, &[Typeless, Unorm, Uint, Snorm, Sint])?),
        53..=59 => (Plain(1, 16), run(53, &[Typeless, Float, Unorm, Unorm, Uint, Snorm, Sint])?),
        60..=64 => (Plain(1, 8), run(60, &[Typeless, Unorm, Uint, Snorm, Sint])?),
        65 => (Alpha, Unorm),
        67 => (Nine, Float),
        70..=72 => (Block(1), run(70, &[Typeless, Unorm, Srgb])?),
        73..=75 => (Block(2), run(73, &[Typeless, Unorm, Srgb])?),
        76..=78 => (Block(3), run(76, &[Typeless, Unorm, Srgb])?),
        79..=81 => (Block(4), run(79, &[Typeless, Unorm, Snorm])?),
        82..=84 => (Block(5), run(82, &[Typeless, Unorm, Snorm])?),
        94..=96 => (Block(6), run(94, &[Typeless, Float, Snorm])?),
        97..=99 => (Block(7), run(97, &[Typeless, Unorm, Srgb])?),
        85 => (B565, Unorm),
        86 => (B5551, Unorm),
        87 => (Bgra, Unorm),
        88 => (Bgrx, Unorm),
        90 => (Bgra, Typeless),
        91 => (Bgra, Srgb),
        92 => (Bgrx, Typeless),
        93 => (Bgrx, Srgb),
        115 => (B4444, Unorm),
        _ => return None,
    })
}

pub fn known(format: u32) -> bool {
    parts(format).is_some()
}
/// Bytes of a texel, or of a block of 4 by 4.
pub fn size(format: u32) -> usize {
    match parts(format).map(|p| p.0) {
        Some(Layout::Plain(channels, bits)) => usize::from(channels) * usize::from(bits) / 8,
        Some(Layout::Alpha) => 1,
        Some(Layout::B565 | Layout::B5551 | Layout::B4444) => 2,
        Some(Layout::Depth32 | Layout::Stencil32 | Layout::Block(1 | 4)) => 8,
        Some(Layout::Block(_)) => 16,
        Some(_) => 4,
        None => 0,
    }
}
/// How many texels one unit is wide and high.
pub fn block(format: u32) -> u32 {
    if matches!(parts(format), Some((Layout::Block(_), _))) { 4 } else { 1 }
}
pub fn seen(format: u32) -> Seen {
    match parts(format).map(|p| p.1) {
        Some(Kind::Uint) => Seen::Uint,
        Some(Kind::Sint) => Seen::Sint,
        Some(Kind::Typeless) | None => Seen::Typeless,
        Some(_) => Seen::Float,
    }
}
/// The family a format can be seen as another of: that of its bits.
pub fn family(format: u32) -> u32 {
    match format {
        1..=4 => 1,
        5..=8 => 5,
        9..=14 => 9,
        15..=18 => 15,
        19..=22 => 19,
        23..=25 => 23,
        27..=32 => 27,
        33..=38 => 33,
        39..=43 => 39,
        44..=47 => 44,
        48..=52 => 48,
        53..=59 => 53,
        60..=64 => 60,
        70..=72 => 70,
        73..=75 => 73,
        76..=78 => 76,
        79..=81 => 79,
        82..=84 => 82,
        87 | 90 | 91 => 90,
        88 | 92 | 93 => 92,
        94..=96 => 94,
        97..=99 => 97,
        other => other,
    }
}
/// May pixels be drawn in it?
pub fn is_target(format: u32) -> bool {
    match parts(format) {
        Some((Layout::Block(_) | Layout::Nine | Layout::Depth24 | Layout::Stencil24 | Layout::Depth32 | Layout::Stencil32, _)) | None => false,
        // D32_FLOAT and D16_UNORM are depths.
        Some((Layout::Plain(3, 32), _)) => false,
        Some((_, kind)) => kind != Kind::Typeless && !matches!(format, 40 | 55),
    }
}
/// The depth formats, as a program may name one: has it a stencil?
pub fn depth(format: u32) -> Option<bool> {
    match format {
        20 | 45 => Some(true),
        40 | 55 => Some(false),
        _ => None,
    }
}

pub fn from_half(half: u16) -> f32 {
    let sign = u32::from(half >> 15) << 31;
    small(u32::from(half & 0x7fff), 10, sign)
}
/// A small number with five bits of exponent and `bits` of fraction.
fn small(value: u32, bits: u32, sign: u32) -> f32 {
    let (exponent, fraction) = (value >> bits, value & ((1 << bits) - 1));
    match exponent {
        0 => {
            let value = fraction as f32 * f32::from_bits((127 - 14 - bits) << 23);
            f32::from_bits(value.to_bits() | sign)
        }
        31 => f32::from_bits(sign | 0x7f80_0000 | fraction << (23 - bits)),
        _ => f32::from_bits(sign | (exponent + 112) << 23 | fraction << (23 - bits)),
    }
}
/// As D3D11 asks: towards zero for what is too large is not done, it becomes
/// infinity; between two values the nearer one, or the even one.
pub fn to_half(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = (bits >> 16 & 0x8000) as u16;
    sign | to_small(bits & 0x7fff_ffff, 10) as u16
}
fn to_small(bits: u32, fraction: u32) -> u32 {
    if bits > 0x7f80_0000 {
        return 31 << fraction | 1 << (fraction - 1);
    }
    let exponent = (bits >> 23) as i32 - 112;
    if exponent >= 31 {
        return 31 << fraction;
    }
    let (value, shift) = if exponent <= 0 {
        // Too small for its leading one to stay hidden.
        (bits & 0x7f_ffff | 0x80_0000, 24 - fraction as i32 - exponent)
    } else {
        ((exponent as u32) << 23 | bits & 0x7f_ffff, 23 - fraction as i32)
    };
    if shift > 25 {
        return 0;
    }
    let half = 1 << (shift - 1);
    let down = value >> shift;
    let rest = value & ((1 << shift) - 1);
    down + u32::from(rest > half || rest == half && down & 1 == 1)
}

pub fn from_srgb(v: f32) -> f32 {
    if v <= 0.040_45 { v / 12.92 } else { libm::powf((v + 0.055) / 1.055, 2.4) }
}
pub fn to_srgb(v: f32) -> f32 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * libm::powf(v, 1.0 / 2.4) - 0.055 }
}
/// All of a byte's, worked out once.
pub struct Tables {
    linear: [f32; 256],
}
impl Default for Tables {
    fn default() -> Self {
        Self { linear: core::array::from_fn(|n| from_srgb(n as f32 / 255.0)) }
    }
}

fn unorm(v: f32, most: u32) -> u32 {
    // Not a number becomes 0.
    (v.clamp(0.0, 1.0) * most as f32 + 0.5) as u32
}
fn snorm(v: f32, most: i32) -> i32 {
    let v = if v.is_nan() { 0.0 } else { v.clamp(-1.0, 1.0) } * most as f32;
    (v + if v < 0.0 { -0.5 } else { 0.5 }) as i32
}

const ONE: u32 = 0x3f80_0000;

/// One channel of `bits` bits, seen as 32.
fn channel(value: u32, bits: u32, kind: Kind) -> u32 {
    let signed = (value << (32 - bits)) as i32 >> (32 - bits);
    match kind {
        Kind::Uint | Kind::Typeless => value,
        Kind::Sint => signed as u32,
        Kind::Unorm | Kind::Srgb => (value as f32 / ((1u64 << bits) - 1) as f32).to_bits(),
        Kind::Snorm => (signed as f32 / ((1u64 << (bits - 1)) - 1) as f32).max(-1.0).to_bits(),
        Kind::Float if bits == 16 => from_half(value as u16).to_bits(),
        Kind::Float => value,
    }
}
fn unchannel(value: u32, bits: u32, kind: Kind) -> u32 {
    let most = if bits == 32 { u32::MAX } else { (1 << bits) - 1 };
    match kind {
        Kind::Typeless => value & most,
        Kind::Uint => value.min(most),
        Kind::Sint => (value as i32).clamp(-(1i64 << (bits - 1)) as i32, ((1i64 << (bits - 1)) - 1) as i32) as u32 & most,
        Kind::Unorm | Kind::Srgb => unorm(f32::from_bits(value), most),
        Kind::Snorm => snorm(f32::from_bits(value), (most >> 1) as i32) as u32 & most,
        Kind::Float if bits == 16 => to_half(f32::from_bits(value)).into(),
        Kind::Float => value,
    }
}

fn number(from: &[u8]) -> u32 {
    let mut all = [0; 4];
    let count = from.len().min(4);
    all[..count].copy_from_slice(&from[..count]);
    u32::from_le_bytes(all)
}

/// A texel as a shader sees it. `from` has all its bytes; blocks are read by
/// [`crate::blocks`].
pub fn read(format: u32, from: &[u8], tables: &Tables) -> [u32; 4] {
    let Some((layout, kind)) = parts(format) else { return [0; 4] };
    let last = if matches!(kind, Kind::Uint | Kind::Sint | Kind::Typeless) { 1 } else { ONE };
    let mut out = [0, 0, 0, last];
    let field = |at: u32, bits: u32| channel(number(from) >> at & ((1 << bits) - 1), bits, kind);
    match layout {
        Layout::Plain(channels, bits) => {
            let bytes = usize::from(bits / 8);
            for (n, one) in out.iter_mut().enumerate().take(channels.into()) {
                *one = channel(number(&from[n * bytes..][..bytes]), bits.into(), kind);
            }
            if kind == Kind::Srgb {
                for n in 0..3 {
                    out[n] = tables.linear[usize::from(from[n])].to_bits();
                }
            }
        }
        Layout::Bgra | Layout::Bgrx => {
            for n in 0..3 {
                let byte = from[2 - n];
                out[n] = if kind == Kind::Srgb { tables.linear[usize::from(byte)].to_bits() } else { channel(byte.into(), 8, kind) };
            }
            if layout == Layout::Bgra {
                out[3] = channel(from[3].into(), 8, Kind::Unorm);
            }
        }
        Layout::Alpha => out = [0, 0, 0, channel(from[0].into(), 8, kind)],
        Layout::Ten => out = [field(0, 10), field(10, 10), field(20, 10), field(30, 2)],
        Layout::Eleven => {
            let all = number(from);
            out = [small(all & 0x7ff, 6, 0).to_bits(), small(all >> 11 & 0x7ff, 6, 0).to_bits(), small(all >> 22, 5, 0).to_bits(), ONE];
        }
        Layout::Nine => {
            let all = number(from);
            let scale = libm::ldexpf(1.0, (all >> 27) as i32 - 24);
            for (n, one) in out.iter_mut().enumerate().take(3) {
                *one = ((all >> (9 * n) & 0x1ff) as f32 * scale).to_bits();
            }
        }
        Layout::B565 => out = [field(11, 5), field(5, 6), field(0, 5), ONE],
        Layout::B5551 => out = [field(10, 5), field(5, 5), field(0, 5), field(15, 1)],
        Layout::B4444 => out = [field(8, 4), field(4, 4), field(0, 4), field(12, 4)],
        Layout::Depth24 => out[0] = channel(number(from) & 0xff_ffff, 24, kind),
        Layout::Stencil24 => out = [0, u32::from(from[3]), 0, 1],
        Layout::Depth32 => out[0] = number(from),
        Layout::Stencil32 => out = [0, u32::from(from[4]), 0, 1],
        Layout::Block(_) => {}
    }
    out
}

/// A pixel's bytes, for the formats that can be drawn in or cleared.
pub fn write(format: u32, value: [u32; 4], to: &mut [u8]) {
    let Some((layout, kind)) = parts(format) else { return };
    let linear = |n: usize| if kind == Kind::Srgb && n < 3 { to_srgb(f32::from_bits(value[n]).clamp(0.0, 1.0)).to_bits() } else { value[n] };
    let field = |n: usize, at: u32, bits: u32| unchannel(value[n], bits, kind) << at;
    let all = match layout {
        Layout::Plain(channels, bits) => {
            let bytes = usize::from(bits / 8);
            for n in 0..usize::from(channels) {
                let one = unchannel(linear(n), bits.into(), kind);
                to[n * bytes..][..bytes].copy_from_slice(&one.to_le_bytes()[..bytes]);
            }
            return;
        }
        Layout::Bgra | Layout::Bgrx => {
            for n in 0..3 {
                to[2 - n] = unchannel(linear(n), 8, kind) as u8;
            }
            to[3] = if layout == Layout::Bgra { unchannel(value[3], 8, Kind::Unorm) as u8 } else { 255 };
            return;
        }
        Layout::Alpha => unchannel(value[3], 8, kind),
        Layout::Ten => field(0, 0, 10) | field(1, 10, 10) | field(2, 20, 10) | field(3, 30, 2),
        Layout::Eleven => {
            let one = |n: usize, bits: u32| {
                let v = value[n];
                // There is no sign: what is below zero is zero.
                if v >> 31 == 1 && v & 0x7fff_ffff <= 0x7f80_0000 { 0 } else { to_small(v & 0x7fff_ffff, bits) }
            };
            one(0, 6) | one(1, 6) << 11 | one(2, 5) << 22
        }
        Layout::B565 => field(0, 11, 5) | field(1, 5, 6) | field(2, 0, 5),
        Layout::B5551 => field(0, 10, 5) | field(1, 5, 5) | field(2, 0, 5) | field(3, 15, 1),
        Layout::B4444 => field(0, 8, 4) | field(1, 4, 4) | field(2, 0, 4) | field(3, 12, 4),
        _ => return,
    };
    let count = size(format).min(4);
    to[..count].copy_from_slice(&all.to_le_bytes()[..count]);
}

/// A depth, and the stencil beside it, in the three forms there are.
pub fn read_depth(format: u32, from: &[u8]) -> (f32, u8) {
    match format {
        20 => (f32::from_bits(number(from)), from[4]),
        45 => ((number(from) & 0xff_ffff) as f32 / 0xff_ffff as f32, from[3]),
        55 => (number(&from[..2]) as f32 / 65535.0, 0),
        _ => (f32::from_bits(number(from)), 0),
    }
}
pub fn write_depth(format: u32, depth: Option<f32>, stencil: Option<u8>, to: &mut [u8]) {
    if let Some(depth) = depth {
        match format {
            45 => {
                // More than 24 bits of an f32 are not there to be rounded.
                let value = (f64::from(depth.clamp(0.0, 1.0)) * f64::from(0xff_ffff) + 0.5) as u32;
                to[..3].copy_from_slice(&value.to_le_bytes()[..3]);
            }
            55 => to[..2].copy_from_slice(&(unorm(depth, 0xffff) as u16).to_le_bytes()),
            _ => to[..4].copy_from_slice(&depth.to_le_bytes()),
        }
    }
    match (stencil, format) {
        (Some(stencil), 20) => to[4] = stencil,
        (Some(stencil), 45) => to[3] = stencil,
        _ => {}
    }
}
/// As a depth is kept, so that it is compared as it will be read.
pub fn as_kept(format: u32, depth: f32) -> f32 {
    match format {
        45 => (f64::from(depth.clamp(0.0, 1.0)) * f64::from(0xff_ffff) + 0.5) as u32 as f32 / 0xff_ffff as f32,
        55 => unorm(depth, 0xffff) as f32 / 65535.0,
        _ => depth,
    }
}

/// All formats that are there.
pub fn all() -> Vec<u32> {
    (1..=115).filter(|&n| known(n)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_value_of_small_formats_comes_back() {
        let tables = Tables::default();
        for format in all().into_iter().filter(|&f| (is_target(f) && seen(f) != Seen::Typeless) && size(f) <= 2) {
            for value in 0..1u32 << (8 * size(format)) {
                let bytes = value.to_le_bytes();
                let mut back = [0; 4];
                let texel = read(format, &bytes[..size(format)], &tables);
                write(format, texel, &mut back[..size(format)]);
                // -128 and -127 are both -1; what is not a number stays one.
                let lowest = matches!(format, 51 | 58 | 63) && read(format, &back[..size(format)], &tables) == texel;
                let nan = format == 54 && value & 0x7c00 == 0x7c00;
                assert!(back == bytes || lowest || nan, "format {format}: {value:x} became {back:x?}");
            }
        }
        for byte in 0..=255u8 {
            let mut back = [0; 4];
            write(29, read(29, &[byte, 7, 9, byte], &tables), &mut back);
            assert_eq!(back, [byte, 7, 9, byte]);
        }
    }

    #[test]
    fn halves_are_rounded_to_the_nearest() {
        for half in 0..=0xffffu16 {
            let value = from_half(half);
            if value.is_nan() {
                assert!(from_half(to_half(value)).is_nan());
                continue;
            }
            assert_eq!(to_half(value), half);
            // Half way to the next one: the even one of both.
            if value.is_finite() && half & 0x7fff != 0x7bff {
                let middle = (f64::from(value) + f64::from(from_half(half + 1))) / 2.0;
                assert_eq!(to_half(middle as f32), if half & 1 == 0 { half } else { half + 1 });
            }
        }
        assert_eq!((to_half(65504.0), to_half(65519.9), to_half(65520.0), to_half(-1e9)), (0x7bff, 0x7bff, 0x7c00, 0xfc00));
        assert_eq!((from_half(0x3c00), from_half(1), from_half(0xc000)), (1.0, 5.960_464_5e-8, -2.0));
    }

    #[test]
    fn channels_are_where_they_belong() {
        let tables = Tables::default();
        let floats = |f, b: &[u8]| read(f, b, &tables).map(f32::from_bits);
        assert_eq!(floats(28, &[255, 0, 51, 102]), [1.0, 0.0, 0.2, 0.4]);
        assert_eq!(floats(87, &[255, 0, 51, 102]), [0.2, 0.0, 1.0, 0.4]);
        assert_eq!(floats(88, &[255, 0, 51, 102])[3], 1.0);
        assert_eq!(floats(85, &0xf800u16.to_le_bytes()), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(floats(24, &(1023u32 | 1 << 30).to_le_bytes()), [1.0, 0.0, 0.0, 1.0 / 3.0]);
        assert_eq!(read(42, &[1, 2, 3, 4], &tables), [0x0403_0201, 0, 0, 1]);
        assert_eq!(read(32, &[255, 1, 0, 0], &tables), [u32::MAX, 1, 0, 0]);
        let mut to = [0; 4];
        write(26, [1.0f32, 0.5, 2.0, 0.0].map(f32::to_bits), &mut to);
        assert_eq!(floats(26, &to), [1.0, 0.5, 2.0, 1.0]);
        write(26, [-1.0f32, 1e9, 0.0, 0.0].map(f32::to_bits), &mut to);
        assert_eq!(floats(26, &to), [0.0, f32::INFINITY, 0.0, 1.0]);
        assert_eq!(floats(67, &(256u32 | 16 << 27).to_le_bytes()), [1.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn depths_are_kept_beside_stencils() {
        for format in [20, 40, 45, 55] {
            let mut bytes = [0; 8];
            for depth in [0.0, 0.25, 0.333, 1.0] {
                write_depth(format, Some(depth), Some(200), &mut bytes);
                let (back, stencil) = read_depth(format, &bytes);
                assert_eq!(back, as_kept(format, depth));
                assert!((back - depth).abs() < 1e-5);
                assert_eq!(stencil, if depth_has_stencil(format) { 200 } else { 0 });
                write_depth(format, None, Some(3), &mut bytes);
                assert_eq!(read_depth(format, &bytes).0, back);
            }
        }
        fn depth_has_stencil(format: u32) -> bool {
            depth(format).unwrap()
        }
    }

    #[test]
    fn what_can_be_drawn_in() {
        for (format, target, bytes) in [(28, true, 4), (71, false, 8), (77, false, 16), (45, false, 4), (6, false, 12), (10, true, 8), (27, false, 4), (2, true, 16), (91, true, 4), (0, false, 0), (200, false, 0)] {
            assert_eq!((is_target(format), size(format)), (target, bytes), "{format}");
        }
        assert_eq!((family(28), family(87), family(41), block(98), block(28)), (27, 90, 39, 4, 1));
    }
}
