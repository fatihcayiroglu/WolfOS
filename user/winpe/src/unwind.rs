//! Going back up an x86-64 Windows stack (ADR-0515): what `RtlLookupFunctionEntry`
//! and `RtlVirtualUnwind` do, from the tables every image carries.
//!
//! The tables are the image's, so they are checked like the rest of it. The
//! stack is read through [`Memory`], which says no to an address that is not
//! the program's.

/// Registers by their number in instructions: RAX, RCX, RDX, RBX, RSP, RBP, RSI,
/// RDI, R8 to R15.
pub const RSP: usize = 4;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Registers {
    pub general: [u64; 16],
    pub rip: u64,
    pub xmm: [u128; 16],
}

pub trait Memory {
    fn word(&self, at: u64) -> Option<u64>;
}

/// A function's entry in the exception table: addresses inside the image.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Function {
    pub begin: u32,
    pub end: u32,
    pub info: u32,
    /// Where the entry itself is.
    pub at: usize,
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?))
}
fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at.checked_add(2)?)?.try_into().ok()?))
}

fn entry(image: &[u8], at: usize) -> Option<Function> {
    Some(Function { begin: u32_at(image, at)?, end: u32_at(image, at + 4)?, info: u32_at(image, at + 8)?, at })
}

/// The function `rip` is in, from the table at `table`, sorted by address.
pub fn find(image: &[u8], (table, length): (usize, usize), rip: u32) -> Option<Function> {
    let (mut low, mut high) = (0, length / 12);
    while low < high {
        let middle = (low + high) / 2;
        let f = entry(image, table + middle * 12)?;
        if rip < f.begin {
            high = middle;
        } else if rip >= f.end {
            low = middle + 1;
        } else {
            return Some(f);
        }
    }
    None
}

/// A function's own handler of exceptions and unwinding.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Handler {
    /// Bit 0: it takes exceptions; bit 1: it is told of unwinding.
    pub kind: u8,
    pub at: u32,
    /// Where the data for it is in the image.
    pub data: usize,
}

/// One step up: the registers as the caller has them, the frame's address, and
/// the function's handler.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Step {
    pub caller: Registers,
    pub frame: u64,
    pub handler: Option<Handler>,
}

/// A function without an entry keeps nothing: its return address is on top.
pub fn leaf(r: &Registers, memory: &impl Memory) -> Option<Registers> {
    let mut up = *r;
    up.rip = memory.word(r.general[RSP])?;
    up.general[RSP] = r.general[RSP].wrapping_add(8);
    Some(up)
}

/// How far into the epilogue `rip` is, if it is in one: an optional addition to
/// RSP, pops, and a return or a jump. The registers after what is left of it.
fn epilogue(image: &[u8], f: &Function, rip: u32, r: &Registers, memory: &impl Memory) -> Option<Registers> {
    let mut at = rip as usize;
    let end = f.end as usize;
    let byte = |at: usize| image.get(at).copied().filter(|_| at < end);
    let mut up = *r;
    let signed = |v: u32| i64::from(v as i32) as u64;
    match (byte(at)?, byte(at + 1), byte(at + 2)) {
        (0x48, Some(0x83), Some(0xc4)) => {
            up.general[RSP] = up.general[RSP].wrapping_add(i64::from(byte(at + 3)? as i8) as u64);
            at += 4;
        }
        (0x48, Some(0x81), Some(0xc4)) => {
            up.general[RSP] = up.general[RSP].wrapping_add(signed(u32_at(image, at + 3)?));
            at += 7;
        }
        // lea rsp, [frame + offset]
        (rex @ (0x48 | 0x49), Some(0x8d), Some(modrm)) if modrm & 0x38 == 0x20 && modrm & 7 != 4 => {
            let base = usize::from(modrm & 7) + if rex & 1 != 0 { 8 } else { 0 };
            let (offset, length) = match modrm >> 6 {
                0 if modrm & 7 != 5 => (0, 3),
                1 => (i64::from(byte(at + 3)? as i8) as u64, 4),
                2 => (signed(u32_at(image, at + 3)?), 7),
                _ => return None,
            };
            up.general[RSP] = up.general[base].wrapping_add(offset);
            at += length;
        }
        _ => {}
    }
    loop {
        let (register, length) = match (byte(at)?, byte(at + 1)) {
            (op @ 0x58..=0x5f, _) => (usize::from(op - 0x58), 1),
            (0x41, Some(op @ 0x58..=0x5f)) => (usize::from(op - 0x58) + 8, 2),
            _ => break,
        };
        up.general[register] = memory.word(up.general[RSP])?;
        up.general[RSP] = up.general[RSP].wrapping_add(8);
        at += length;
    }
    let returns = match (byte(at)?, byte(at + 1)) {
        (0xc3 | 0xc2, _) | (0xf3, Some(0xc3)) => true,
        // A jump out of the function, or through memory, is a call in its place.
        (0xeb, Some(by)) => outside(f, (at + 2).wrapping_add_signed(isize::from(by as i8))),
        (0xe9, _) => outside(f, (at + 5).wrapping_add_signed(u32_at(image, at + 1)? as i32 as isize)),
        (0xff, Some(0x25)) => true,
        (0x48..=0x4f, Some(0xff)) => image.get(at + 2).is_some_and(|m| m & 0x38 == 0x20),
        _ => false,
    };
    if !returns {
        return None;
    }
    leaf(&up, memory)
}

fn outside(f: &Function, to: usize) -> bool {
    !(f.begin as usize + 1..f.end as usize).contains(&to)
}

/// One step up from `rip`, in `f`, of the image at `base`.
pub fn step(image: &[u8], base: u64, f: Function, r: &Registers, memory: &impl Memory) -> Option<Step> {
    let rip = u32::try_from(r.rip.wrapping_sub(base)).ok()?;
    let mut f = f;
    // An entry may name another entry as its own.
    if f.info & 1 != 0 {
        f = entry(image, (f.info & !1) as usize)?;
    }
    let mut up = *r;
    let into = rip.wrapping_sub(f.begin);
    let head = |f: &Function| image.get(f.info as usize..f.info as usize + 4);
    let first = head(&f)?;
    let (prologue, frame_byte) = (first[1], first[3]);
    let in_prologue = into < u32::from(prologue);
    // The frame, for the handler: where RSP is once the prologue is through.
    let frame_register = usize::from(frame_byte & 15);
    let mut frame = r.general[RSP];
    if frame_register != 0 && (!in_prologue || set_already(image, &f, into)?) {
        frame = r.general[frame_register].wrapping_sub(u64::from(frame_byte >> 4) * 16);
    }
    if !in_prologue && let Some(caller) = epilogue(image, &f, rip, r, memory) {
        return Some(Step { caller, frame, handler: None });
    }
    let handler = (!in_prologue).then(|| handler(image, &f)).flatten();
    let mut machine = false;
    let mut chained = false;
    for _ in 0..32 {
        let info = f.info as usize;
        let head = head(&f)?;
        if head[0] & 7 != 1 && head[0] & 7 != 2 {
            return None;
        }
        let count = usize::from(head[2]);
        let base_of_saves = frame;
        let mut n = 0;
        while n < count {
            let slot = |n: usize| u16_at(image, info + 4 + n * 2);
            let code = slot(n)?;
            let (offset, op, more) = (code as u8, (code >> 8) as u8 & 15, usize::from(code >> 12));
            // Not done yet, if the prologue is still running.
            let done = chained || !in_prologue || u32::from(offset) <= into;
            let taken = match op {
                0 | 2 | 3 | 10 => 1,
                1 if more == 0 => 2,
                1 => 3,
                4 | 8 => 2,
                5 | 9 => 3,
                6 if head[0] & 7 == 2 => 1,
                6 => 2,
                7 => 3,
                _ => return None,
            };
            if n + taken > count {
                return None;
            }
            let long = || Some(u64::from(slot(n + 1)?) | u64::from(slot(n + 2)?) << 16);
            if done {
                match op {
                    0 => {
                        up.general[more] = memory.word(up.general[RSP])?;
                        up.general[RSP] = up.general[RSP].wrapping_add(8);
                    }
                    1 => {
                        let by = if more == 0 { u64::from(slot(n + 1)?) * 8 } else { long()? };
                        up.general[RSP] = up.general[RSP].wrapping_add(by);
                    }
                    2 => up.general[RSP] = up.general[RSP].wrapping_add(more as u64 * 8 + 8),
                    3 => up.general[RSP] = up.general[frame_register].wrapping_sub(u64::from(frame_byte >> 4) * 16),
                    4 | 5 => {
                        let by = if op == 4 { u64::from(slot(n + 1)?) * 8 } else { long()? };
                        up.general[more] = memory.word(base_of_saves.wrapping_add(by))?;
                    }
                    8 | 9 => {
                        let by = if op == 8 { u64::from(slot(n + 1)?) * 16 } else { long()? };
                        let at = base_of_saves.wrapping_add(by);
                        up.xmm[more] = u128::from(memory.word(at)?) | u128::from(memory.word(at.wrapping_add(8))?) << 64;
                    }
                    10 => {
                        // An interrupt's frame, with an error code or without.
                        let at = up.general[RSP].wrapping_add(if more == 1 { 8 } else { 0 });
                        up.rip = memory.word(at)?;
                        up.general[RSP] = memory.word(at.wrapping_add(24))?;
                        machine = true;
                    }
                    _ => {}
                }
            }
            n += taken;
        }
        if head[0] >> 3 & 4 == 0 {
            if !machine {
                up = leaf(&up, memory)?;
            }
            return Some(Step { caller: up, frame, handler });
        }
        f = entry(image, info + 4 + count.next_multiple_of(2) * 2)?;
        chained = true;
    }
    None
}

/// Whether the prologue has set the frame register at `into`.
fn set_already(image: &[u8], f: &Function, into: u32) -> Option<bool> {
    let info = f.info as usize;
    let count = usize::from(*image.get(info + 2)?);
    let mut n = 0;
    while n < count {
        let code = u16_at(image, info + 4 + n * 2)?;
        if code >> 8 & 15 == 3 {
            return Some(u32::from(code as u8) <= into);
        }
        n += match (code >> 8 & 15, code >> 12) {
            (1, 0) | (4 | 6 | 8, _) => 2,
            (1 | 5 | 7 | 9, _) => 3,
            _ => 1,
        };
    }
    Some(false)
}

fn handler(image: &[u8], f: &Function) -> Option<Handler> {
    let info = f.info as usize;
    let kind = *image.get(info)? >> 3;
    let count = usize::from(*image.get(info + 2)?);
    let after = info + 4 + count.next_multiple_of(2) * 2;
    (kind & 3 != 0 && kind & 4 == 0).then_some(Handler { kind: kind & 3, at: u32_at(image, after)?, data: after + 4 })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: u64 = 0x80_0100_0000;
    const STACK: u64 = 0x5000;

    struct Stack(Vec<u64>);
    impl Memory for Stack {
        fn word(&self, at: u64) -> Option<u64> {
            let at = at.checked_sub(STACK)?;
            (at % 8 == 0).then(|| self.0.get(at as usize / 8).copied())?
        }
    }

    /// An image with one function at 0x100 and its tables at 0 and 0x40.
    fn image(code: &[u8], info: &[u8]) -> (Vec<u8>, Function) {
        let mut image = vec![0; 0x400];
        for (at, value) in [(0, 0x100u32), (4, 0x100 + code.len() as u32), (8, 0x40)] {
            image[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        image[0x100..0x100 + code.len()].copy_from_slice(code);
        image[0x40..0x40 + info.len()].copy_from_slice(info);
        let f = find(&image, (0, 12), 0x100).unwrap();
        (image, f)
    }

    fn at(rip: u32, rsp: u64) -> Registers {
        let mut general = core::array::from_fn(|n| 0x1000 + n as u64);
        general[RSP] = rsp;
        Registers { general, rip: BASE + u64::from(rip), xmm: [0; 16] }
    }

    /// push rbx; push rsi; sub rsp, 0x28; nop; add rsp, 0x28; pop rsi; pop rbx; ret
    const CODE: [u8; 14] = [0x53, 0x56, 0x48, 0x83, 0xec, 0x28, 0x90, 0x48, 0x83, 0xc4, 0x28, 0x5e, 0x5b, 0xc3];
    const INFO: [u8; 20] = [0x09, 6, 3, 0, 6, 0x42, 2, 0x60, 1, 0x30, 0, 0, 0x80, 1, 0, 0, 0xd, 0xa, 0, 0];

    #[test]
    fn from_every_instruction_the_caller_is_the_same() {
        let (image, f) = image(&CODE, &INFO);
        // From the bottom: 5 words of the frame, RSI, RBX and where to return.
        let stack = Stack(vec![0, 0, 0, 0, 0, 0x66, 0xbb, 0xcafe, 0]);
        let top = STACK + 0x38;
        for (offset, pushed) in [(0, 0), (1, 1), (2, 2), (6, 7), (7, 7), (11, 2), (12, 1), (13, 0)] {
            let mut r = at(0x100 + offset, top - pushed * 8);
            // What is popped, or not yet pushed, is in the register.
            if offset == 0 || offset == 13 { r.general[3] = 0xbb; }
            if offset < 2 || offset >= 12 { r.general[6] = 0x66; }
            let step = step(&image, BASE, f, &r, &stack).unwrap();
            assert_eq!((step.caller.rip, step.caller.general[RSP]), (0xcafe, top + 8), "at {offset}");
            assert_eq!((step.caller.general[3], step.caller.general[6]), (0xbb, 0x66), "at {offset}");
            assert_eq!(step.caller.general[5], 0x1005);
            // Its handler is asked only while the function has its frame.
            let handler = Handler { kind: 1, at: 0x180, data: 0x50 };
            assert_eq!(step.handler, (offset == 6).then_some(handler), "at {offset}");
        }
    }

    #[test]
    fn a_frame_register_says_where_the_frame_is() {
        // push rbp; sub rsp, 0x20; lea rbp, [rsp + 0x20]; then RSP moves.
        let code = [0x55, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8d, 0x6c, 0x24, 0x20, 0x90, 0x90];
        let (image, f) = image(&code, &[1, 10, 3, 0x25, 10, 3, 5, 0x32, 1, 0x50, 0, 0]);
        let stack = Stack(vec![0, 0, 0, 0, 0x55, 0xcafe]);
        let mut r = at(0x10b, STACK - 0x700);
        r.general[5] = STACK + 0x20;
        let step = step(&image, BASE, f, &r, &stack).unwrap();
        assert_eq!((step.caller.rip, step.caller.general[RSP], step.caller.general[5]), (0xcafe, STACK + 0x30, 0x55));
        assert_eq!(step.frame, STACK);
    }

    #[test]
    fn saved_registers_and_an_interrupts_frame() {
        // Allocated 0x30, RDI saved at 0x20 and XMM6 at 0x10.
        let (image, f) = image(&[0x90; 32], &[1, 16, 5, 0, 16, 0x68, 1, 0, 12, 0x74, 4, 0, 4, 0x52, 0, 0]);
        let stack = Stack(vec![0, 0, 7, 8, 0x77, 0, 0xcafe]);
        let up = step(&image, BASE, f, &at(0x118, STACK), &stack).unwrap().caller;
        assert_eq!((up.rip, up.general[7], up.xmm[6]), (0xcafe, 0x77, 7 | 8 << 64));

        let (image, f) = crate::unwind::tests::image(&[0x90; 32], &[1, 0, 1, 0, 0, 0x1a]);
        let stack = Stack(vec![0xe, 0xcafe, 0x33, 0x202, 0x9000, 0x2b]);
        let up = step(&image, BASE, f, &at(0x118, STACK), &stack).unwrap().caller;
        assert_eq!((up.rip, up.general[RSP]), (0xcafe, 0x9000));
    }

    #[test]
    fn a_stack_or_table_that_makes_no_sense_ends_it() {
        let (mut image, f) = image(&CODE, &INFO);
        let r = at(0x106, STACK);
        assert_eq!(step(&image, BASE, f, &r, &Stack(vec![0; 7])), None);
        assert!(step(&image, BASE, f, &r, &Stack(vec![0; 8])).is_some());
        for byte in 0x40..0x54 {
            for value in [0, 0x1f, 0x7f, 0xff] {
                let old = core::mem::replace(&mut image[byte], value);
                let _ = step(&image, BASE, f, &r, &Stack(vec![0; 64]));
                image[byte] = old;
            }
        }
        // A chain that goes round.
        image[0x40..0x50].copy_from_slice(&[0x21, 0, 0, 0, 0, 1, 0, 0, 0x20, 1, 0, 0, 0x40, 0, 0, 0]);
        assert_eq!(step(&image, BASE, f, &r, &Stack(vec![0; 64])), None);
        assert_eq!(find(&image, (0, 12), 0xff), None);
        assert_eq!(find(&image, (0, 12), 0x10e), None);
        assert_eq!(find(&image, (0x3fc, 12), 0x100), None);
    }
}
