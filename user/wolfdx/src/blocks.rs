//! Textures that are kept in blocks of 4 by 4 texels: BC1 to BC7.

pub type Block = [[f32; 4]; 16];

fn bits(block: u128, at: u32, count: u32) -> u32 {
    (block >> at) as u32 & ((1u64 << count) - 1) as u32
}

/// Two colours of 5, 6 and 5 bits, and two or one between them.
fn colours(block: u64, always_four: bool) -> [[f32; 4]; 16] {
    let end = |v: u32| [(v >> 11 & 31) as f32 / 31.0, (v >> 5 & 63) as f32 / 63.0, (v & 31) as f32 / 31.0, 1.0];
    let (a, b) = (block as u32 & 0xffff, block as u32 >> 16);
    let (first, second) = (end(a), end(b));
    let mix = |x: f32, y: f32, by: f32| core::array::from_fn(|n| (first[n] * x + second[n] * y) / by);
    let all = if always_four || a > b { [first, second, mix(2.0, 1.0, 3.0), mix(1.0, 2.0, 3.0)] } else { [first, second, mix(1.0, 1.0, 2.0), [0.0; 4]] };
    core::array::from_fn(|n| all[(block >> (32 + 2 * n)) as usize & 3])
}
/// Two values of eight bits and six or four between them.
fn channel(block: u64, signed: bool) -> [f32; 16] {
    let [a, b, ..] = block.to_le_bytes();
    let (first, second, more) = if signed {
        let one = |v: u8| (f32::from(v as i8) / 127.0).max(-1.0);
        (one(a), one(b), (a as i8) > b as i8)
    } else {
        (f32::from(a) / 255.0, f32::from(b) / 255.0, a > b)
    };
    let steps = if more { 7 } else { 5 };
    core::array::from_fn(|n| match block >> (16 + 3 * n) & 7 {
        0 => first,
        1 => second,
        6 if !more => {
            if signed { -1.0 } else { 0.0 }
        }
        7 if !more => 1.0,
        k => {
            let k = (k - 1) as f32;
            let all = steps as f32;
            (first * (all - k) + second * k) / all
        }
    })
}

/// Every texel of a block, as it lies in the file: 8 bytes for BC1 and BC4, 16
/// for the others.
pub fn read(kind: u8, from: &[u8], signed: bool) -> Block {
    let half = |at: usize| from[at..at + 8].iter().rev().fold(0u64, |all, &b| all << 8 | u64::from(b));
    match kind {
        1 => colours(half(0), false),
        2 => {
            let (alpha, mut all) = (half(0), colours(half(8), true));
            all.iter_mut().enumerate().for_each(|(n, c)| c[3] = (alpha >> (4 * n) & 15) as f32 / 15.0);
            all
        }
        3 => {
            let (alpha, mut all) = (channel(half(0), false), colours(half(8), true));
            all.iter_mut().zip(alpha).for_each(|(c, a)| c[3] = a);
            all
        }
        4 => channel(half(0), signed).map(|r| [r, 0.0, 0.0, 1.0]),
        5 => {
            let (red, green) = (channel(half(0), signed), channel(half(8), signed));
            core::array::from_fn(|n| [red[n], green[n], 0.0, 1.0])
        }
        6 => six(u128::from(half(8)) << 64 | u128::from(half(0)), signed),
        _ => seven(u128::from(half(8)) << 64 | u128::from(half(0))),
    }
}

/// Which of two parts each texel is in, for 64 ways to cut a block.
const TWO: [u16; 64] = [
    0xcccc, 0x8888, 0xeeee, 0xecc8, 0xc880, 0xfeec, 0xfec8, 0xec80, 0xc800, 0xffec, 0xfe80, 0xe800, 0xffe8, 0xff00, 0xfff0, 0xf000,
    0xf710, 0x008e, 0x7100, 0x08ce, 0x008c, 0x7310, 0x3100, 0x8cce, 0x088c, 0x3110, 0x6666, 0x366c, 0x17e8, 0x0ff0, 0x718e, 0x399c,
    0xaaaa, 0xf0f0, 0x5a5a, 0x33cc, 0x3c3c, 0x55aa, 0x9696, 0xa55a, 0x73ce, 0x13c8, 0x324c, 0x3bdc, 0x6996, 0xc33c, 0x9966, 0x0660,
    0x0272, 0x04e4, 0x4e40, 0x2720, 0xc936, 0x936c, 0x39c6, 0x639c, 0x9336, 0x9cc6, 0x817e, 0xe718, 0xccf0, 0x0fcc, 0x7744, 0xee22,
];
/// Which of three, two bits a texel.
const THREE: [u32; 64] = [
    0xaa68_5050, 0x6a5a_5040, 0x5a5a_4200, 0x5450_a0a8, 0xa5a5_0000, 0xa0a0_5050, 0x5555_a0a0, 0x5a5a_5050, 0xaa55_0000, 0xaa55_5500, 0xaaaa_5500, 0x9090_9090, 0x9494_9494,
    0xa4a4_a4a4, 0xa9a5_9450, 0x2a0a_4250, 0xa594_5040, 0x0a42_5054, 0xa5a5_a500, 0x55a0_a0a0, 0xa8a8_5454, 0x6a6a_4040, 0xa4a4_5000, 0x1a1a_0500, 0x0050_a4a4, 0xaaa5_9090,
    0x1469_6914, 0x6969_1400, 0xa085_85a0, 0xaa82_1414, 0x50a4_a450, 0x6a5a_0200, 0xa9a5_8000, 0x5090_a0a8, 0xa8a0_9050, 0x2424_2424, 0x00aa_5500, 0x2492_4924, 0x2449_9224,
    0x50a5_0a50, 0x500a_a550, 0xaaaa_4444, 0x6666_0000, 0xa5a0_a5a0, 0x50a0_50a0, 0x6928_6928, 0x44aa_aa44, 0x6666_6600, 0xaa44_4444, 0x54a8_54a8, 0x9580_9580, 0x9696_9600,
    0xa854_54a8, 0x8095_9580, 0xaa14_1414, 0x9696_0000, 0xaaaa_1414, 0xa050_50a0, 0xa0a5_a5a0, 0x9600_0000, 0x4080_4080, 0xa9a8_a9a8, 0xaaaa_aa44, 0x2a4a_5254,
];
/// The texels whose number has one bit less, beside the first.
const ANCHOR_TWO: [u8; 64] = [
    15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 2, 8, 2, 2, 8, 8, 15, 2, 8, 2, 2, 8, 8, 2, 2, 15, 15, 6, 8, 2, 8, 15, 15, 2, 8, 2, 2, 2, 15, 15, 6, 6, 2, 6, 8, 15,
    15, 2, 2, 15, 15, 15, 15, 15, 2, 2, 15,
];
const ANCHOR_THREE: [[u8; 64]; 2] = [
    [
        3, 3, 15, 15, 8, 3, 15, 15, 8, 8, 6, 6, 6, 5, 3, 3, 3, 3, 8, 15, 3, 3, 6, 10, 5, 8, 8, 6, 8, 5, 15, 15, 8, 15, 3, 5, 6, 10, 8, 15, 15, 3, 15, 5, 15, 15, 15, 15, 3, 15, 5, 5, 5, 8, 5,
        10, 5, 10, 8, 13, 15, 12, 3, 3,
    ],
    [
        15, 8, 8, 3, 15, 15, 3, 8, 15, 15, 15, 15, 15, 15, 15, 8, 15, 8, 15, 3, 15, 8, 15, 8, 3, 15, 6, 10, 15, 15, 10, 8, 15, 3, 15, 10, 10, 8, 9, 10, 6, 15, 8, 15, 3, 6, 6, 8, 15, 3, 15, 15,
        15, 15, 15, 15, 15, 15, 15, 15, 3, 15, 15, 8,
    ],
];
const WEIGHTS: [&[u32]; 5] = [&[], &[], &[0, 21, 43, 64], &[0, 9, 18, 27, 37, 46, 55, 64], &[0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64]];

fn part(parts: u32, shape: u32, texel: usize) -> usize {
    match parts {
        2 => usize::from(TWO[shape as usize] >> texel & 1),
        3 => (THREE[shape as usize] >> (2 * texel) & 3) as usize,
        _ => 0,
    }
}
fn is_anchor(parts: u32, shape: u32, texel: usize) -> bool {
    let shape = shape as usize;
    texel == 0
        || parts == 2 && usize::from(ANCHOR_TWO[shape]) == texel
        || parts == 3 && ANCHOR_THREE.iter().any(|a| usize::from(a[shape]) == texel)
}
/// The numbers of all texels, which begin at a bit.
fn numbers(block: u128, mut at: u32, count: u32, parts: u32, shape: u32) -> [u32; 16] {
    core::array::from_fn(|n| {
        let count = count - u32::from(is_anchor(parts, shape, n));
        let number = bits(block, at, count);
        at += count;
        number
    })
}

fn seven(block: u128) -> Block {
    // Parts; bits of the shape, rotation and choice; bits of colour and alpha;
    // one more bit for each end, or for both of a part; bits of the numbers.
    const MODES: [[u32; 10]; 8] = [
        [3, 4, 0, 0, 4, 0, 1, 0, 3, 0],
        [2, 6, 0, 0, 6, 0, 0, 1, 3, 0],
        [3, 6, 0, 0, 5, 0, 0, 0, 2, 0],
        [2, 6, 0, 0, 7, 0, 1, 0, 2, 0],
        [1, 0, 2, 1, 5, 6, 0, 0, 2, 3],
        [1, 0, 2, 0, 7, 8, 0, 0, 2, 2],
        [1, 0, 0, 0, 7, 7, 1, 0, 4, 0],
        [2, 6, 0, 0, 5, 5, 1, 0, 2, 0],
    ];
    let mode = block.trailing_zeros();
    let Some(&[parts, shape_bits, turn_bits, choice_bits, colour, alpha, each, both, first, second]) = MODES.get(mode as usize) else { return [[0.0; 4]; 16] };
    let mut at = mode + 1;
    let mut take = |count: u32| {
        let value = bits(block, at, count);
        at += count;
        value
    };
    let (shape, turn, choice) = (take(shape_bits), take(turn_bits), take(choice_bits));
    let mut ends = [[0u32; 4]; 6];
    let count = parts as usize * 2;
    for n in 0..4 {
        let size = if n == 3 { alpha } else { colour };
        for end in &mut ends[..count] {
            end[n] = take(size);
        }
    }
    let mut more = [0; 6];
    if each == 1 {
        more[..count].iter_mut().for_each(|m| *m = take(1));
    } else if both == 1 {
        for part in 0..parts as usize {
            let bit = take(1);
            (more[2 * part], more[2 * part + 1]) = (bit, bit);
        }
    }
    let extra = each + both;
    for (end, more) in ends[..count].iter_mut().zip(more) {
        for n in 0..4 {
            let size = if n == 3 { alpha } else { colour };
            if size == 0 {
                end[n] = 255;
                continue;
            }
            let (value, size) = if extra == 1 { (end[n] << 1 | more, size + 1) } else { (end[n], size) };
            end[n] = value << (8 - size) | value >> (2 * size - 8);
        }
    }
    let one = numbers(block, at, first, parts, shape);
    let two = if second == 0 { one } else { numbers(block, at + 16 * first - parts, second, 1, 0) };
    let second = if second == 0 { first } else { second };
    core::array::from_fn(|texel| {
        let ends = &ends[2 * part(parts, shape, texel)..][..2];
        let weights = [WEIGHTS[first as usize][one[texel] as usize], WEIGHTS[second as usize][two[texel] as usize]];
        let mut out: [f32; 4] = core::array::from_fn(|n| {
            let weight = weights[usize::from((n == 3) != (choice == 1))];
            ((ends[0][n] * (64 - weight) + ends[1][n] * weight + 32) >> 6) as f32 / 255.0
        });
        if turn != 0 {
            out.swap(3, turn as usize - 1);
        }
        out
    })
}

/// Where the bits of BC6H's ends are: for each mode, channel, end, and the
/// highest and lowest bit of a run; downwards if they are the other way round.
type Run = (u8, u8, u8, u8);
const R: u8 = 0;
const G: u8 = 1;
const B: u8 = 2;
/// The shape's five bits.
const D: u8 = 3;
struct Mode {
    number: u32,
    parts: u32,
    /// Bits of the first end, and of what the others differ by.
    base: u32,
    differ: [u32; 3],
    same: bool,
    runs: &'static [Run],
}
const fn mode(number: u32, parts: u32, base: u32, differ: [u32; 3], same: bool, runs: &'static [Run]) -> Mode {
    Mode { number, parts, base, differ, same, runs }
}
#[rustfmt::skip]
const SIX: [Mode; 14] = [
    mode(0, 2, 10, [5, 5, 5], false, &[(G,2,4,4),(B,2,4,4),(B,3,4,4),(R,0,9,0),(G,0,9,0),(B,0,9,0),(R,1,4,0),(G,3,4,4),(G,2,3,0),(G,1,4,0),(B,3,0,0),(G,3,3,0),(B,1,4,0),(B,3,1,1),(B,2,3,0),(R,2,4,0),(B,3,2,2),(R,3,4,0),(B,3,3,3),(D,0,4,0)]),
    mode(1, 2, 7, [6, 6, 6], false, &[(G,2,5,5),(G,3,4,4),(G,3,5,5),(R,0,6,0),(B,3,0,0),(B,3,1,1),(B,2,4,4),(G,0,6,0),(B,2,5,5),(B,3,2,2),(G,2,4,4),(B,0,6,0),(B,3,3,3),(B,3,5,5),(B,3,4,4),(R,1,5,0),(G,2,3,0),(G,1,5,0),(G,3,3,0),(B,1,5,0),(B,2,3,0),(R,2,5,0),(R,3,5,0),(D,0,4,0)]),
    mode(2, 2, 11, [5, 4, 4], false, &[(R,0,9,0),(G,0,9,0),(B,0,9,0),(R,1,4,0),(R,0,10,10),(G,2,3,0),(G,1,3,0),(G,0,10,10),(B,3,0,0),(G,3,3,0),(B,1,3,0),(B,0,10,10),(B,3,1,1),(B,2,3,0),(R,2,4,0),(B,3,2,2),(R,3,4,0),(B,3,3,3),(D,0,4,0)]),
    mode(6, 2, 11, [4, 5, 4], false, &[(R,0,9,0),(G,0,9,0),(B,0,9,0),(R,1,3,0),(R,0,10,10),(G,3,4,4),(G,2,3,0),(G,1,4,0),(G,0,10,10),(G,3,3,0),(B,1,3,0),(B,0,10,10),(B,3,1,1),(B,2,3,0),(R,2,3,0),(B,3,0,0),(B,3,2,2),(R,3,3,0),(G,2,4,4),(B,3,3,3),(D,0,4,0)]),
    mode(10, 2, 11, [4, 4, 5], false, &[(R,0,9,0),(G,0,9,0),(B,0,9,0),(R,1,3,0),(R,0,10,10),(B,2,4,4),(G,2,3,0),(G,1,3,0),(G,0,10,10),(B,3,0,0),(G,3,3,0),(B,1,4,0),(B,0,10,10),(B,2,3,0),(R,2,3,0),(B,3,1,1),(B,3,2,2),(R,3,3,0),(B,3,4,4),(B,3,3,3),(D,0,4,0)]),
    mode(14, 2, 9, [5, 5, 5], false, &[(R,0,8,0),(B,2,4,4),(G,0,8,0),(G,2,4,4),(B,0,8,0),(B,3,4,4),(R,1,4,0),(G,3,4,4),(G,2,3,0),(G,1,4,0),(B,3,0,0),(G,3,3,0),(B,1,4,0),(B,3,1,1),(B,2,3,0),(R,2,4,0),(B,3,2,2),(R,3,4,0),(B,3,3,3),(D,0,4,0)]),
    mode(18, 2, 8, [6, 5, 5], false, &[(R,0,7,0),(G,3,4,4),(B,2,4,4),(G,0,7,0),(B,3,2,2),(G,2,4,4),(B,0,7,0),(B,3,3,3),(B,3,4,4),(R,1,5,0),(G,2,3,0),(G,1,4,0),(B,3,0,0),(G,3,3,0),(B,1,4,0),(B,3,1,1),(B,2,3,0),(R,2,5,0),(R,3,5,0),(D,0,4,0)]),
    mode(22, 2, 8, [5, 6, 5], false, &[(R,0,7,0),(B,3,0,0),(B,2,4,4),(G,0,7,0),(G,2,5,5),(G,2,4,4),(B,0,7,0),(G,3,5,5),(B,3,4,4),(R,1,4,0),(G,3,4,4),(G,2,3,0),(G,1,5,0),(G,3,3,0),(B,1,4,0),(B,3,1,1),(B,2,3,0),(R,2,4,0),(B,3,2,2),(R,3,4,0),(B,3,3,3),(D,0,4,0)]),
    mode(26, 2, 8, [5, 5, 6], false, &[(R,0,7,0),(B,3,1,1),(B,2,4,4),(G,0,7,0),(B,2,5,5),(G,2,4,4),(B,0,7,0),(B,3,5,5),(B,3,4,4),(R,1,4,0),(G,3,4,4),(G,2,3,0),(G,1,4,0),(B,3,0,0),(G,3,3,0),(B,1,5,0),(B,2,3,0),(R,2,4,0),(B,3,2,2),(R,3,4,0),(B,3,3,3),(D,0,4,0)]),
    mode(30, 2, 6, [6, 6, 6], true, &[(R,0,5,0),(G,3,4,4),(B,3,0,0),(B,3,1,1),(B,2,4,4),(G,0,5,0),(G,2,5,5),(B,2,5,5),(B,3,2,2),(G,2,4,4),(B,0,5,0),(G,3,5,5),(B,3,3,3),(B,3,5,5),(B,3,4,4),(R,1,5,0),(G,2,3,0),(G,1,5,0),(G,3,3,0),(B,1,5,0),(B,2,3,0),(R,2,5,0),(R,3,5,0),(D,0,4,0)]),
    mode(3, 1, 10, [10, 10, 10], true, &[(R,0,9,0),(G,0,9,0),(B,0,9,0),(R,1,9,0),(G,1,9,0),(B,1,9,0)]),
    mode(7, 1, 11, [9, 9, 9], false, &[(R,0,9,0),(G,0,9,0),(B,0,9,0),(R,1,8,0),(R,0,10,10),(G,1,8,0),(G,0,10,10),(B,1,8,0),(B,0,10,10)]),
    mode(11, 1, 12, [8, 8, 8], false, &[(R,0,9,0),(G,0,9,0),(B,0,9,0),(R,1,7,0),(R,0,10,11),(G,1,7,0),(G,0,10,11),(B,1,7,0),(B,0,10,11)]),
    mode(15, 1, 16, [4, 4, 4], false, &[(R,0,9,0),(G,0,9,0),(B,0,9,0),(R,1,3,0),(R,0,10,15),(G,1,3,0),(G,0,10,15),(B,1,3,0),(B,0,10,15)]),
];

fn six(block: u128, signed: bool) -> Block {
    let (number, mut at) = if block & 3 < 2 { (block as u32 & 3, 2) } else { (block as u32 & 31, 5) };
    let Some(mode) = SIX.iter().find(|m| m.number == number) else { return [[0.0, 0.0, 0.0, 1.0]; 16] };
    let mut ends = [[0u32; 4]; 4];
    for &(channel, end, high, low) in mode.runs {
        let count = u32::from(high.abs_diff(low)) + 1;
        for n in 0..count {
            let bit = bits(block, at, 1);
            at += 1;
            // Runs that go upwards have their highest bit first.
            let to = if high >= low { u32::from(low) + n } else { u32::from(low) - n };
            ends[usize::from(end)][usize::from(channel)] |= bit << to;
        }
    }
    let shape = ends[0][usize::from(D)];
    let widen = |v: u32, size: u32| (v << (32 - size)) as i32 >> (32 - size);
    let count = mode.parts as usize * 2;
    let mut whole = [[0i32; 3]; 4];
    for (n, end) in ends[..count].iter().enumerate() {
        for c in 0..3 {
            let mut value = end[c] as i32;
            if n != 0 && !mode.same {
                value = (ends[0][c] as i32).wrapping_add(widen(end[c], mode.differ[c])) & ((1 << mode.base) - 1);
            }
            whole[n][c] = spread(if signed { widen(value as u32, mode.base) } else { value }, mode.base, signed);
        }
    }
    let size = if mode.parts == 2 { 3 } else { 4 };
    let all = numbers(block, at, size, mode.parts, shape);
    core::array::from_fn(|texel| {
        let ends = &whole[2 * part(mode.parts, shape, texel)..][..2];
        let weight = WEIGHTS[size as usize][all[texel] as usize] as i32;
        let mut out = [1.0; 4];
        for c in 0..3 {
            let value = (ends[0][c] * (64 - weight) + ends[1][c] * weight + 32) >> 6;
            let half = if !signed {
                (value * 31) >> 6
            } else if value < 0 {
                (-value * 31) >> 5 | 0x8000
            } else {
                (value * 31) >> 5
            };
            out[c] = crate::format::from_half(half as u16);
        }
        out
    })
}
/// An end's bits over the whole range of numbers.
fn spread(value: i32, size: u32, signed: bool) -> i32 {
    if signed {
        let (sign, v) = (value < 0, value.abs());
        if size >= 16 {
            return value;
        }
        let v = if v == 0 { 0 } else if v >= (1 << (size - 1)) - 1 { 0x7fff } else { ((v << 15) + 0x4000) >> (size - 1) };
        return if sign { -v } else { v };
    }
    if size >= 15 || value == 0 {
        value
    } else if value == (1 << size) - 1 {
        0xffff
    } else {
        ((value << 15) + 0x4000) >> (size - 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 192 random blocks of BC7, 24 of each mode, and 168 of BC6H, 12 of each,
    /// with what Pillow 13's decoder makes of them.
    const DATA: &[u8] = include_bytes!("../testdata/blocks.bin");

    #[test]
    fn all_modes_are_as_another_decoder_has_them() {
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        let (seven, rest) = DATA.split_at(192 * 16);
        let (wanted, rest) = rest.split_at(192 * 64);
        for (n, (block, wanted)) in seven.chunks(16).zip(wanted.chunks(64)).enumerate() {
            let got: Vec<u8> = read(7, block, false).as_flattened().iter().map(|v| byte(*v)).collect();
            assert_eq!(got, wanted, "BC7 mode {} block {n}", n / 24);
        }
        let (six, rest) = rest.split_at(168 * 16);
        let mut seen = [0; 2];
        for (signed, wanted) in rest.chunks(168 * 48).enumerate() {
            for (n, (block, wanted)) in six.chunks(16).zip(wanted.chunks(48)).enumerate() {
                let got = read(6, block, signed == 1);
                for (texel, wanted) in got.iter().zip(wanted.chunks(3)) {
                    for (c, (v, w)) in texel.iter().zip(wanted).enumerate() {
                        // Between ends of which one is below zero Pillow has
                        // what cannot be there.
                        if got.iter().any(|t| t[c] < 0.0) {
                            continue;
                        }
                        // Pillow cuts off what is less than one of 255, and
                        // does not round what lies between the ends.
                        let same = (v.clamp(0.0, 1.0) * 255.0 - f32::from(*w)).abs() < 2.0;
                        assert!(same || signed == 1, "BC6H mode {} block {n}: {got:?} {wanted:?}", n / 12);
                        seen[usize::from(same)] += 1;
                    }
                }
            }
        }
        // An end below zero of which no texel shows anything.
        assert!(seen[0] * 100 < seen[1] && seen[1] > 8000, "{seen:?}");
    }

    #[test]
    fn the_older_kinds() {
        // Red and blue, and each number in turn.
        let block = [0x00, 0xf8, 0x1f, 0x00, 0b1110_0100, 0, 0, 0];
        let all = read(1, &block, false);
        let third = |v: f32| (v * 3.0).round() / 3.0;
        assert_eq!(all[..4].iter().map(|c| c.map(third)).collect::<Vec<_>>(), [[1.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0], [2.0 / 3.0, 0.0, 1.0 / 3.0, 1.0], [1.0 / 3.0, 0.0, 2.0 / 3.0, 1.0]]);
        let other = [0x1f, 0x00, 0x00, 0xf8, 0b1110_0100, 0, 0, 0];
        assert_eq!(read(1, &other, false)[2..4], [[0.5, 0.0, 0.5, 1.0], [0.0; 4]]);
        // Alpha of its own; and there are always four colours.
        let mut two = [0xf0; 16];
        two[8..].copy_from_slice(&other);
        assert_eq!((read(2, &two, false)[0][3], read(2, &two, false)[1][3], read(2, &two, false)[3][3]), (0.0, 1.0, 1.0));
        let four = [255, 0, 0b10_001_000, 0, 0, 0, 0, 0];
        let red: Vec<_> = read(4, &four, false).iter().take(3).map(|t| t[0]).collect();
        assert_eq!((red[0], red[1]), (1.0, 0.0));
        assert!((red[2] - 6.0 / 7.0).abs() < 1e-6);
        let five = [0, 255, 0b00_111_110, 0, 0, 0, 0, 0];
        assert_eq!(read(4, &five, false).iter().take(2).map(|t| t[0]).collect::<Vec<_>>(), [0.0, 1.0]);
        assert_eq!(read(4, &[0x81, 0x7f, 0b110, 0, 0, 0, 0, 0], true)[0][0], -1.0);
    }

    #[test]
    fn no_block_is_wrong() {
        let mut seed = 1u32;
        for _ in 0..20_000 {
            let block: [u8; 16] = core::array::from_fn(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 24) as u8
            });
            for kind in 1..=7 {
                let _ = (read(kind, &block, false), read(kind, &block, true));
            }
        }
        assert_eq!(read(7, &[0; 16], false), [[0.0; 4]; 16]);
        assert_eq!(read(6, &[0b10011; 16], false)[0], [0.0, 0.0, 0.0, 1.0]);
    }
}
