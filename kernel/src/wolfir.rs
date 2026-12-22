//! WolfIR (ADR-0359): the fragment programs WolfGFX runs for each pixel a
//! triangle covers, checked whole before any runs.
//!
//! - A program is straight-line code, at most `MAX_OPS` instructions of four
//!   bytes, ending with OUT. It has no jumps or loops, so every run ends
//!   after at most `MAX_OPS` steps, and it touches nothing but its own
//!   eight registers, the fragment's inputs and the list's textures.
//! - Registers hold integers; colours are 0 to 255 a channel, texture
//!   coordinates 0 to 255 across the texture. MUL keeps the scale
//!   (`a * b / 256`), so channel arithmetic needs no division.
//! - `check` refuses any unknown opcode, register, input, texture slot or
//!   a program that does not end with OUT; `run` then cannot fail.
//!
//! Pure: no allocation, no floating point. WolfShader (the Rust SDK's
//! `wolfshader`) compiles a readable form into these bytes.

/// Instructions one program may have.
pub const MAX_OPS: usize = 64;
/// Registers r0 to r7.
pub const REGISTERS: usize = 8;
/// Texture slots a list may fill.
pub const TEXTURES: usize = 4;

/// `IN r, i`: r = input i (`R`, `G`, `B`, `A`, `U`, `V`, `X`, `Y`, `Z`).
pub const OP_IN: u8 = 1;
/// `CONST r, k`: r = k, a signed 16-bit value in the next two bytes.
pub const OP_CONST: u8 = 2;
/// `ADD r, a, b` and the rest: r = a op b.
pub const OP_ADD: u8 = 3;
pub const OP_SUB: u8 = 4;
/// r = a * b / 256.
pub const OP_MUL: u8 = 5;
pub const OP_MIN: u8 = 6;
pub const OP_MAX: u8 = 7;
/// `TEX r, slot, c`: r = the texel at u = rc, v = r(c+1), packed as
/// 0xRRGGBB.
pub const OP_TEX: u8 = 8;
/// `CHAN r, a, n`: r = channel n (0 red, 1 green, 2 blue) of packed `a`.
pub const OP_CHAN: u8 = 9;
/// `OUT r, g, b`: the pixel's colour from three registers, each clamped.
pub const OP_OUT: u8 = 10;

/// Fragment inputs, by index.
pub const IN_R: u8 = 0;
pub const IN_G: u8 = 1;
pub const IN_B: u8 = 2;
pub const IN_A: u8 = 3;
pub const IN_U: u8 = 4;
pub const IN_V: u8 = 5;
pub const IN_X: u8 = 6;
pub const IN_Y: u8 = 7;
pub const IN_Z: u8 = 8;
/// How many inputs a fragment has.
pub const INPUTS: usize = 9;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Empty, too long, not whole instructions, or not ending with OUT.
    Length,
    /// An instruction this version does not know, or OUT before the end.
    Opcode { at: usize },
    /// A register, input, slot or channel out of range.
    Operand { at: usize },
}

/// What a fragment knows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fragment {
    pub inputs: [i32; INPUTS],
}

/// A texture as a list holds it: its size and colours, 0xAARRGGBB.
#[derive(Clone, Copy, Debug)]
pub struct Texture<'a> {
    pub width: usize,
    pub height: usize,
    pub texels: &'a [u32],
}

impl Texture<'_> {
    /// The texel at `u`, `v` (0 to 255 across), clamped to the edge.
    pub fn sample(&self, u: i32, v: i32) -> u32 {
        if self.width == 0 || self.height == 0 || self.texels.len() < self.width * self.height {
            return 0;
        }
        let x = (u.clamp(0, 255) as usize * self.width / 256).min(self.width - 1);
        let y = (v.clamp(0, 255) as usize * self.height / 256).min(self.height - 1);
        self.texels[y * self.width + x]
    }
}

/// Check a program whole: Ok(instructions) or the first problem.
pub fn check(program: &[u8]) -> Result<usize, Error> {
    if program.is_empty() || program.len() % 4 != 0 || program.len() / 4 > MAX_OPS {
        return Err(Error::Length);
    }
    let count = program.len() / 4;
    for at in 0..count {
        let [op, a, b, c] = [program[4 * at], program[4 * at + 1], program[4 * at + 2], program[4 * at + 3]];
        let reg = |r: u8| (r as usize) < REGISTERS;
        let ok = match op {
            OP_IN => reg(a) && (b as usize) < INPUTS && c == 0,
            OP_CONST => reg(a),
            OP_ADD | OP_SUB | OP_MUL | OP_MIN | OP_MAX => reg(a) && reg(b) && reg(c),
            OP_TEX => reg(a) && (b as usize) < TEXTURES && (c as usize) < REGISTERS - 1,
            OP_CHAN => reg(a) && reg(b) && c < 3,
            OP_OUT if at == count - 1 => reg(a) && reg(b) && reg(c),
            _ => return Err(Error::Opcode { at }),
        };
        if !ok {
            return Err(Error::Operand { at });
        }
    }
    if program[4 * (count - 1)] != OP_OUT {
        return Err(Error::Length);
    }
    Ok(count)
}

/// Run a checked program for one fragment: its colour, 0xRRGGBB.
pub fn run(program: &[u8], fragment: &Fragment, textures: &[Texture<'_>; TEXTURES]) -> u32 {
    let mut r = [0i32; REGISTERS];
    for op in program.chunks_exact(4) {
        let (a, b, c) = (op[1] as usize % REGISTERS, op[2] as usize, op[3] as usize % REGISTERS);
        let (x, y) = (r[b % REGISTERS], r[c]);
        r[a] = match op[0] {
            OP_IN => fragment.inputs[b % INPUTS],
            OP_CONST => i16::from_le_bytes([op[2], op[3]]) as i32,
            OP_ADD => x.saturating_add(y),
            OP_SUB => x.saturating_sub(y),
            OP_MUL => ((x as i64 * y as i64) >> 8).clamp(i32::MIN as i64, i32::MAX as i64) as i32,
            OP_MIN => x.min(y),
            OP_MAX => x.max(y),
            OP_TEX => {
                (textures[b % TEXTURES].sample(y, r[(c + 1) % REGISTERS]) & 0x00ff_ffff) as i32
            }
            OP_CHAN => (x >> (16 - 8 * (op[3] as i32 % 3))) & 0xff,
            OP_OUT => {
                let channel = |v: i32| v.clamp(0, 255) as u32;
                return channel(r[a]) << 16 | channel(r[b % REGISTERS]) << 8 | channel(r[c]);
            }
            _ => 0,
        };
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn op(code: u8, a: u8, b: u8, c: u8) -> [u8; 4] {
        [code, a, b, c]
    }
    fn program(ops: &[[u8; 4]]) -> Vec<u8> {
        ops.concat()
    }
    fn konst(r: u8, k: i16) -> [u8; 4] {
        let [lo, hi] = k.to_le_bytes();
        [OP_CONST, r, lo, hi]
    }
    const NONE: [Texture<'static>; TEXTURES] = [Texture { width: 0, height: 0, texels: &[] }; TEXTURES];

    fn fragment(r: i32, g: i32, b: i32, u: i32, v: i32) -> Fragment {
        Fragment { inputs: [r, g, b, 255, u, v, 0, 0, 0] }
    }

    #[test]
    fn a_program_shades_from_its_inputs() {
        // Half the red, all the green, blue from a constant: 0x40ff20.
        let p = program(&[
            op(OP_IN, 0, IN_R, 0), konst(1, 128), op(OP_MUL, 0, 0, 1),
            op(OP_IN, 2, IN_G, 0), konst(3, 0x20), op(OP_OUT, 0, 2, 3),
        ]);
        assert_eq!(check(&p), Ok(6));
        assert_eq!(run(&p, &fragment(0x80, 0xff, 0, 0, 0), &NONE), 0x40ff20);
        // Channels clamp to 0..255.
        let p = program(&[konst(0, 999), konst(1, -5), op(OP_ADD, 2, 0, 1), op(OP_OUT, 0, 1, 2)]);
        assert_eq!(run(&p, &Fragment::default(), &NONE), 0xff00ff);
    }

    #[test]
    fn textures_are_sampled_and_split_into_channels() {
        let texels = [0x11_2233, 0x44_5566, 0x77_8899, 0xaa_bbcc];
        let mut textures = NONE;
        textures[1] = Texture { width: 2, height: 2, texels: &texels };
        // The texel at the fragment's u and v; its green doubled.
        let p = program(&[
            op(OP_IN, 0, IN_U, 0), op(OP_IN, 1, IN_V, 0), op(OP_TEX, 3, 1, 0),
            op(OP_CHAN, 4, 3, 1), op(OP_ADD, 4, 4, 4), op(OP_CHAN, 5, 3, 0), op(OP_CHAN, 6, 3, 2),
            op(OP_OUT, 5, 4, 6),
        ]);
        assert_eq!(check(&p), Ok(8));
        assert_eq!(run(&p, &fragment(0, 0, 0, 0, 0), &textures), 0x11_4433);
        assert_eq!(run(&p, &fragment(0, 0, 0, 200, 0), &textures), 0x44_aa66);
        assert_eq!(run(&p, &fragment(0, 0, 0, 0, 200), &textures), 0x77_ff99, "green clamps");
        // Out of range coordinates clamp to the edge.
        assert_eq!(textures[1].sample(-50, 999), 0x77_8899);
        assert_eq!(NONE[0].sample(10, 10), 0);
    }

    #[test]
    fn anything_but_a_whole_checked_program_is_refused() {
        let out = op(OP_OUT, 0, 0, 0);
        assert_eq!(check(&[]), Err(Error::Length));
        assert_eq!(check(&out[..3]), Err(Error::Length));
        assert_eq!(check(&program(&[konst(0, 1)])), Err(Error::Length), "no OUT");
        assert_eq!(check(&program(&[out, konst(0, 1), out])), Err(Error::Opcode { at: 0 }), "OUT before the end");
        assert_eq!(check(&program(&vec![out; MAX_OPS + 1])), Err(Error::Length));
        assert_eq!(check(&program(&vec![out; 1])), Ok(1));
        for bad in [
            op(0, 0, 0, 0), op(11, 0, 0, 0), op(0xff, 0, 0, 0),
        ] {
            assert_eq!(check(&program(&[bad, out])), Err(Error::Opcode { at: 0 }));
        }
        for bad in [
            op(OP_IN, 8, 0, 0), op(OP_IN, 0, 9, 0), op(OP_IN, 0, 0, 1), konst(8, 0),
            op(OP_ADD, 0, 8, 0), op(OP_MUL, 0, 0, 200), op(OP_TEX, 0, 4, 0), op(OP_TEX, 0, 0, 7),
            op(OP_CHAN, 0, 0, 3),
        ] {
            assert_eq!(check(&program(&[bad, out])), Err(Error::Operand { at: 0 }), "{bad:?}");
        }
        assert_eq!(check(&program(&[op(OP_OUT, 0, 0, 8)])), Err(Error::Operand { at: 0 }));
    }
}
