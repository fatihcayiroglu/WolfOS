//! WolfShader (ADR-0359): compiles fragment programs from a readable form
//! into WolfIR, the instructions WolfGFX's SHADER command takes.
//!
//! One statement a line; `#` starts a comment.
//!
//! ```text
//! r0 = in u          # an input: r g b a u v x y z
//! r1 = 200           # a constant, -32768 to 32767
//! r2 = mul r0 r1     # add sub mul min max: mul is a * b / 256
//! r3 = tex 0 r0      # texture slot 0 at u = r0, v = r1
//! r4 = chan r3 g     # a channel of a texel: r g b
//! out r4 r4 r2       # the pixel's red, green and blue; the last line
//! ```
//!
//! The kernel checks every program again before it runs one.

/// Instructions one program may have (WolfIR's limit).
pub const MAX_OPS: usize = 64;

/// Why a line did not compile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// A line that is not a statement, or an unknown operation.
    Syntax,
    /// A register past r7, an unknown input, slot or channel, or a
    /// constant out of range.
    Operand,
    /// More than `MAX_OPS` statements.
    TooLong,
    /// No `out`, or a statement after it.
    Out,
}

/// A compiled program: its bytes, four an instruction.
pub struct Program {
    bytes: [u8; 4 * MAX_OPS],
    len: usize,
}

impl Program {
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

fn register(word: &str) -> Result<u8, Error> {
    match word.strip_prefix('r').and_then(|n| n.parse::<u8>().ok()) {
        Some(n) if n < 8 => Ok(n),
        Some(_) => Err(Error::Operand),
        None => Err(Error::Syntax),
    }
}

/// Compile `source`: the program, or the line (from 1) and what is wrong.
pub fn compile(source: &str) -> Result<Program, (usize, Error)> {
    let mut program = Program { bytes: [0; 4 * MAX_OPS], len: 0 };
    let mut ended = false;
    for (number, line) in source.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let fail = |error| (number + 1, error);
        if ended {
            return Err(fail(Error::Out));
        }
        if program.len == program.bytes.len() {
            return Err(fail(Error::TooLong));
        }
        let op = statement(line).map_err(fail)?;
        ended = op[0] == 10;
        program.bytes[program.len..program.len + 4].copy_from_slice(&op);
        program.len += 4;
    }
    if !ended {
        return Err((source.lines().count(), Error::Out));
    }
    Ok(program)
}

fn statement(line: &str) -> Result<[u8; 4], Error> {
    let mut words = line.split_whitespace();
    let first = words.next().ok_or(Error::Syntax)?;
    if first == "out" {
        let mut r = [0u8; 3];
        for slot in &mut r {
            *slot = register(words.next().ok_or(Error::Syntax)?)?;
        }
        return if words.next().is_some() { Err(Error::Syntax) } else { Ok([10, r[0], r[1], r[2]]) };
    }
    let target = register(first)?;
    if words.next() != Some("=") {
        return Err(Error::Syntax);
    }
    let rest: [Option<&str>; 4] = [words.next(), words.next(), words.next(), words.next()];
    let op = match rest {
        [Some("in"), Some(input), None, None] => {
            let index = ["r", "g", "b", "a", "u", "v", "x", "y", "z"].iter().position(|&n| n == input);
            [1, target, index.ok_or(Error::Operand)? as u8, 0]
        }
        [Some(value), None, None, None] => {
            let value = value.parse::<i32>().map_err(|_| Error::Syntax)?;
            let [lo, hi] = i16::try_from(value).map_err(|_| Error::Operand)?.to_le_bytes();
            [2, target, lo, hi]
        }
        [Some(name), Some(a), Some(b), None] if ["add", "sub", "mul", "min", "max"].contains(&name) => {
            let code = 3 + ["add", "sub", "mul", "min", "max"].iter().position(|&n| n == name).unwrap_or(0) as u8;
            [code, target, register(a)?, register(b)?]
        }
        [Some("tex"), Some(slot), Some(uv), None] => {
            let slot = slot.parse::<u8>().ok().filter(|&s| s < 4).ok_or(Error::Operand)?;
            let uv = register(uv)?;
            if uv == 7 {
                return Err(Error::Operand);
            }
            [8, target, slot, uv]
        }
        [Some("chan"), Some(a), Some(channel), None] => {
            let channel = ["r", "g", "b"].iter().position(|&n| n == channel).ok_or(Error::Operand)?;
            [9, target, register(a)?, channel as u8]
        }
        _ => return Err(Error::Syntax),
    };
    Ok(op)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_compile_to_wolfir() {
        let program = compile(
            "# a texture, its green doubled\n\
             r0 = in u\n r1 = in v\n\n r3 = tex 2 r0   # slot 2\n r4 = chan r3 g\n r4 = add r4 r4\n\
             r5 = -300\n r6 = mul r4 r5\n r6 = max r6 r5\n out r4 r4 r6\n",
        )
        .unwrap();
        assert_eq!(
            program.as_bytes(),
            [
                1, 0, 4, 0, 1, 1, 5, 0, 8, 3, 2, 0, 9, 4, 3, 1, 3, 4, 4, 4, 2, 5, 0xd4, 0xfe, 5, 6, 4, 5, 7, 6, 6, 5,
                10, 4, 4, 6,
            ]
        );
    }

    #[test]
    fn mistakes_name_their_line() {
        assert_eq!(compile("r0 = in q\nout r0 r0 r0").err(), Some((1, Error::Operand)));
        assert_eq!(compile("r8 = 1\nout r0 r0 r0").err(), Some((1, Error::Operand)));
        assert_eq!(compile("r0 = 40000\nout r0 r0 r0").err(), Some((1, Error::Operand)));
        assert_eq!(compile("r0 = tex 4 r0\nout r0 r0 r0").err(), Some((1, Error::Operand)));
        assert_eq!(compile("r0 = tex 0 r7\nout r0 r0 r0").err(), Some((1, Error::Operand)));
        assert_eq!(compile("r0 = chan r1 a\nout r0 r0 r0").err(), Some((1, Error::Operand)));
        assert_eq!(compile("r0 = div r1 r2\nout r0 r0 r0").err(), Some((1, Error::Syntax)));
        assert_eq!(compile("r0 + 1\nout r0 r0 r0").err(), Some((1, Error::Syntax)));
        assert_eq!(compile("x0 = 1\nout r0 r0 r0").err(), Some((1, Error::Syntax)));
        assert_eq!(compile("out r0 r0").err(), Some((1, Error::Syntax)));
        assert_eq!(compile("r0 = 1\n").err(), Some((1, Error::Out)));
        assert_eq!(compile("out r0 r0 r0\nr0 = 1").err(), Some((2, Error::Out)));
        let long: String = "r0 = 1\n".repeat(64) + "out r0 r0 r0\n";
        assert_eq!(compile(&long).err(), Some((65, Error::TooLong)));
        let fits: String = "r0 = 1\n".repeat(63) + "out r0 r0 r0\n";
        assert_eq!(compile(&fits).map(|p| p.as_bytes().len()).ok(), Some(256));
    }
}
