//! Runs a shader on many lanes at once: vertices, pixels, or a group of
//! threads. Every instruction is done for all lanes before the next, so that
//! pixels know their neighbours and a group's threads wait for nobody.

use alloc::{vec, vec::Vec};
use core::cell::Cell;

use crate::format::{self, Tables};
use crate::math;
use crate::shader::{File, Index, Op, Operand, Reads, Relative, Shader};
use crate::texture::{Buffer, Dimension, Memory, Sampler, Texture};

/// A resource or a view of one that shaders write.
pub enum View<'a> {
    Nothing,
    Texture(Texture<'a>),
    Buffer(Buffer<'a>),
}

/// What a program has bound for a stage.
pub struct Bound<'a> {
    pub tables: &'a Tables,
    pub constants: Vec<Memory<'a>>,
    pub samplers: Vec<Sampler>,
    pub resources: Vec<View<'a>>,
    pub unordered: &'a [View<'a>],
}

/// What a geometry shader gave out: a vertex, or that a strip ends.
#[derive(Clone, Debug, PartialEq)]
pub enum Emitted {
    Vertex(u32, Vec<[u32; 4]>),
    Cut(u32),
}

/// Registers, for a shader and a number of lanes.
pub struct Machine {
    pub lanes: usize,
    temps: Vec<u32>,
    arrays: Vec<Vec<u32>>,
    /// Registers, their components, and in each the lanes; with several
    /// vertices, one after the other.
    pub input: Vec<u32>,
    pub output: Vec<u32>,
    /// A hull's or a domain's constants for the whole patch.
    pub patch: Vec<u32>,
    pub depth: Vec<u32>,
    pub coverage_out: Vec<u32>,
    pub coverage: Vec<u32>,
    pub primitive: Vec<u32>,
    pub instance: Vec<u32>,
    pub point: Vec<u32>,
    /// A compute shader's thread and group, component after component.
    pub thread: Vec<u32>,
    pub thread_in_group: Vec<u32>,
    pub group: [u32; 3],
    /// Lanes that were discarded.
    pub gone: Vec<u32>,
    pub emitted: Vec<Vec<Emitted>>,
    shared: Vec<Vec<u8>>,
    shared_records: Vec<Option<u32>>,
    on: Vec<u32>,
    a: Vec<u32>,
    b: Vec<u32>,
    c: Vec<u32>,
    d: Vec<u32>,
    out: Vec<u32>,
}

enum Open {
    If { outer: Vec<u32>, on: Vec<u32> },
    Loop { outer: Vec<u32>, broke: Vec<u32>, next: Vec<u32> },
    Switch { outer: Vec<u32>, broke: Vec<u32>, value: Vec<u32>, other: Vec<u32> },
}

const REGISTERS: usize = 32;

#[inline]
fn f(v: u32) -> f32 {
    f32::from_bits(v)
}
#[inline]
fn flag(v: bool) -> u32 {
    if v { u32::MAX } else { 0 }
}
/// Lanes put together that belong together.
#[inline]
fn choose(on: u32, new: u32, old: u32) -> u32 {
    new & on | old & !on
}
fn any(on: &[u32]) -> bool {
    on.iter().fold(0, |a, b| a | b) != 0
}

impl Machine {
    /// `vertices` is how many each lane of a geometry, hull or domain shader
    /// gets; 1 for the others.
    pub fn new(shader: &Shader, lanes: usize, vertices: usize) -> Self {
        let four = || vec![0; 4 * lanes];
        Self {
            lanes,
            temps: vec![0; shader.temps as usize * 4 * lanes],
            arrays: shader.arrays.iter().map(|&n| vec![0; n as usize * 4 * lanes]).collect(),
            input: vec![0; vertices * REGISTERS * 4 * lanes],
            output: vec![0; REGISTERS * 4 * lanes],
            patch: vec![0; REGISTERS * 4 * lanes],
            depth: vec![0; lanes],
            coverage_out: vec![u32::MAX; lanes],
            coverage: vec![0; lanes],
            primitive: vec![0; lanes],
            instance: vec![0; lanes],
            point: vec![0; 3 * lanes],
            thread: vec![0; 3 * lanes],
            thread_in_group: vec![0; 3 * lanes],
            group: [0; 3],
            gone: vec![0; lanes],
            emitted: Vec::new(),
            shared: shader.shared.iter().map(|s| vec![0; s.0 as usize]).collect(),
            shared_records: shader.shared.iter().map(|s| s.1).collect(),
            on: vec![0; lanes],
            a: four(),
            b: four(),
            c: four(),
            d: four(),
            out: four(),
        }
    }

    fn related(&self, by: &Relative, lane: usize) -> u32 {
        let n = self.lanes;
        let at = (by.register as usize * 4 + usize::from(by.component)) * n + lane;
        match by.array {
            None => self.temps[at],
            Some(array) => self.arrays[array as usize][at],
        }
    }
    fn place(&self, index: &Index, lane: usize) -> usize {
        index.base.wrapping_add(index.more.map_or(0, |by| self.related(&by, lane))) as usize
    }

    /// Bring an operand's components in `wanted` to `to`.
    fn fetch(&self, bound: &Bound, shader: &Shader, o: &Operand, wanted: u8, to: &mut [u32]) {
        let n = self.lanes;
        // One after the other; what is not wanted is left as it is.
        let comps = || (0..4usize).filter(|c| wanted >> c & 1 == 1).map(|c| (c, usize::from(o.swizzle[c])));
        let broadcast = |to: &mut [u32], values: [u32; 4]| {
            for (c, s) in comps() {
                to[c * n..][..n].fill(values[s]);
            }
        };
        let registers = |to: &mut [u32], from: &[u32], registers: usize| {
            for (c, s) in comps() {
                match from.get((registers * 4 + s) * n..(registers * 4 + s + 1) * n) {
                    Some(from) => to[c * n..][..n].copy_from_slice(from),
                    None => to[c * n..][..n].fill(0),
                }
            }
        };
        // Which register is another for each lane.
        let each = |to: &mut [u32], place: &dyn Fn(usize, usize) -> u32| {
            for (c, s) in comps() {
                for lane in 0..n {
                    to[c * n + lane] = place(lane, s);
                }
            }
        };
        let [first, second] = &o.index;
        match o.file {
            File::Temp => registers(to, &self.temps, first.base as usize),
            File::Output => registers(to, &self.output, first.base as usize),
            File::Array => {
                let from = &self.arrays[first.base as usize];
                if second.more.is_none() {
                    registers(to, from, second.base as usize);
                } else {
                    each(to, &|lane, s| from.get(self.place(second, lane).wrapping_mul(4).wrapping_add(s).wrapping_mul(n).wrapping_add(lane)).copied().unwrap_or(0));
                }
            }
            File::Input | File::InputPoint | File::OutputPoint => {
                let vertices = o.file != File::Input || !matches!(shader.stage, crate::shader::Stage::Vertex | crate::shader::Stage::Pixel | crate::shader::Stage::Compute);
                if first.more.is_none() && second.more.is_none() {
                    let register = if vertices { first.base as usize * REGISTERS + second.base as usize } else { first.base as usize };
                    registers(to, &self.input, register);
                } else {
                    each(to, &|lane, s| {
                        let register = if vertices {
                            let register = self.place(second, lane);
                            if register < REGISTERS { self.place(first, lane).wrapping_mul(REGISTERS).wrapping_add(register) } else { usize::MAX }
                        } else {
                            self.place(first, lane)
                        };
                        self.input.get(register.wrapping_mul(4).wrapping_add(s).wrapping_mul(n).wrapping_add(lane)).copied().filter(|_| register < 1 << 16).unwrap_or(0)
                    });
                }
            }
            File::PatchConstant => {
                if first.more.is_none() {
                    registers(to, &self.patch, first.base as usize);
                } else {
                    each(to, &|lane, s| {
                        let register = self.place(first, lane);
                        if register < REGISTERS { self.patch[(register * 4 + s) * n + lane] } else { 0 }
                    });
                }
            }
            File::Immediate => broadcast(to, o.value),
            File::Constant => {
                let from = bound.constants.get(first.base as usize).copied().unwrap_or_default();
                let word = |register: usize, s: usize| {
                    let at = register.saturating_mul(16).saturating_add(s * 4);
                    from.get(at..at.saturating_add(4)).map_or(0, |b| u32::from_le_bytes([b[0].get(), b[1].get(), b[2].get(), b[3].get()]))
                };
                if second.more.is_none() {
                    broadcast(to, core::array::from_fn(|s| word(second.base as usize, s)));
                } else {
                    each(to, &|lane, s| word(self.place(second, lane), s));
                }
            }
            File::Carried => each(to, &|lane, s| shader.carried.get(self.place(first, lane)).map_or(0, |row| row[s])),
            File::Primitive => self.single(&self.primitive, to, wanted),
            File::Coverage => self.single(&self.coverage, to, wanted),
            File::Instance | File::ControlPoint => self.single(&self.instance, to, wanted),
            File::DomainPoint => registers3(to, &self.point, comps(), n),
            File::Thread => registers3(to, &self.thread, comps(), n),
            File::ThreadInGroup => registers3(to, &self.thread_in_group, comps(), n),
            File::Group => broadcast(to, [self.group[0], self.group[1], self.group[2], 0]),
            File::FlatThread => {
                let [x, y, _] = shader.group;
                each(to, &|lane, _| self.thread_in_group[lane] + x * (self.thread_in_group[n + lane] + y * self.thread_in_group[2 * n + lane]));
            }
            _ => broadcast(to, [0; 4]),
        }
    }
    fn single(&self, from: &[u32], to: &mut [u32], wanted: u8) {
        for c in (0..4).filter(|c| wanted >> c & 1 == 1) {
            to[c * self.lanes..][..self.lanes].copy_from_slice(from);
        }
    }

    /// Bring a source there, as floating point numbers or as whole ones.
    fn source(&mut self, bound: &Bound, shader: &Shader, op: &Op, number: usize, wanted: u8, to: usize, float: bool) {
        let mut into = core::mem::take(self.scratch(to));
        let o = &op.operands[number];
        self.fetch(bound, shader, o, wanted, &mut into);
        if o.negate || o.absolute {
            for c in (0..4).filter(|c| wanted >> c & 1 == 1) {
                for v in &mut into[c * self.lanes..][..self.lanes] {
                    if float {
                        if o.absolute {
                            *v &= 0x7fff_ffff;
                        }
                        if o.negate {
                            *v ^= 0x8000_0000;
                        }
                    } else {
                        if o.absolute {
                            *v = (*v as i32).unsigned_abs();
                        }
                        if o.negate {
                            *v = v.wrapping_neg();
                        }
                    }
                }
            }
        }
        *self.scratch(to) = into;
    }
    fn scratch(&mut self, which: usize) -> &mut Vec<u32> {
        match which {
            0 => &mut self.a,
            1 => &mut self.b,
            2 => &mut self.c,
            _ => &mut self.d,
        }
    }

    /// Write `out`'s components to an operand, in the lanes that are on.
    fn store(&mut self, op: &Op, number: usize) {
        self.store_masked(op, number, 15);
    }
    fn store_masked(&mut self, op: &Op, number: usize, only: u8) {
        let n = self.lanes;
        let o = &op.operands[number];
        let mask = o.mask & only;
        if op.saturate {
            for c in (0..4).filter(|c| mask >> c & 1 == 1) {
                for v in &mut self.out[c * n..][..n] {
                    let one = f(*v);
                    // What is no number becomes 0.
                    *v = if one > 0.0 { one.min(1.0) } else { 0.0 }.to_bits();
                }
            }
        }
        let [first, second] = o.index;
        // Another register for each lane.
        let (more, count) = match o.file {
            File::Array => (second, self.arrays[first.base as usize].len() / 4 / n),
            _ => (first, REGISTERS),
        };
        if matches!(o.file, File::Array | File::Output | File::PatchConstant | File::OutputPoint) && more.more.is_some() {
            for lane in 0..n {
                let register = self.place(&more, lane);
                if self.on[lane] == 0 || register >= count {
                    continue;
                }
                for c in (0..4).filter(|c| mask >> c & 1 == 1) {
                    let value = self.out[c * n + lane];
                    let to = match o.file {
                        File::Array => &mut self.arrays[first.base as usize],
                        File::PatchConstant => &mut self.patch,
                        _ => &mut self.output,
                    };
                    to[(register * 4 + c) * n + lane] = value;
                }
            }
            return;
        }
        let (to, register): (&mut [u32], usize) = match o.file {
            File::Temp => (&mut self.temps, first.base as usize),
            File::Array => (&mut self.arrays[first.base as usize], second.base as usize),
            File::Output | File::OutputPoint => (&mut self.output, first.base as usize),
            File::PatchConstant => (&mut self.patch, first.base as usize),
            File::Depth => (&mut self.depth, 0),
            File::CoverageOut => (&mut self.coverage_out, 0),
            _ => return,
        };
        for c in (0..4).filter(|c| mask >> c & 1 == 1) {
            // Depth and coverage have one component only.
            let Some(to) = to.get_mut((register * 4 + c) * n..(register * 4 + c + 1) * n) else { continue };
            for ((to, new), on) in to.iter_mut().zip(&self.out[c * n..][..n]).zip(&self.on) {
                *to = choose(*on, *new, *to);
            }
        }
    }

    #[inline]
    fn one(&mut self, op: &Op, bound: &Bound, shader: &Shader, float: bool, by: impl Fn(u32) -> u32) {
        let mask = op.operands[0].mask;
        self.source(bound, shader, op, 1, mask, 0, float);
        let n = self.lanes;
        for c in (0..4).filter(|c| mask >> c & 1 == 1) {
            for (to, a) in self.out[c * n..][..n].iter_mut().zip(&self.a[c * n..][..n]) {
                *to = by(*a);
            }
        }
        self.store(op, 0);
    }
    #[inline]
    fn two(&mut self, op: &Op, bound: &Bound, shader: &Shader, float: bool, by: impl Fn(u32, u32) -> u32) {
        let mask = op.operands[0].mask;
        self.source(bound, shader, op, 1, mask, 0, float);
        self.source(bound, shader, op, 2, mask, 1, float);
        let n = self.lanes;
        for c in (0..4).filter(|c| mask >> c & 1 == 1) {
            for ((to, a), b) in self.out[c * n..][..n].iter_mut().zip(&self.a[c * n..][..n]).zip(&self.b[c * n..][..n]) {
                *to = by(*a, *b);
            }
        }
        self.store(op, 0);
    }
    #[inline]
    fn three(&mut self, op: &Op, bound: &Bound, shader: &Shader, float: bool, by: impl Fn(u32, u32, u32) -> u32) {
        let mask = op.operands[0].mask;
        for source in 0..3 {
            self.source(bound, shader, op, source + 1, mask, source, float);
        }
        let n = self.lanes;
        for c in (0..4).filter(|c| mask >> c & 1 == 1) {
            let sources = self.a[c * n..][..n].iter().zip(&self.b[c * n..][..n]).zip(&self.c[c * n..][..n]);
            for (to, ((a, b), c)) in self.out[c * n..][..n].iter_mut().zip(sources) {
                *to = by(*a, *b, *c);
            }
        }
        self.store(op, 0);
    }
    /// Two answers from two sources.
    fn pair(&mut self, op: &Op, bound: &Bound, shader: &Shader, by: impl Fn(u32, u32) -> [u32; 2]) {
        let mask = op.operands[0].mask | op.operands[1].mask;
        self.source(bound, shader, op, 2, mask, 0, false);
        self.source(bound, shader, op, 3, mask, 1, false);
        for which in 0..2 {
            for ((to, a), b) in self.out.iter_mut().zip(&self.a).zip(&self.b) {
                *to = by(*a, *b)[which];
            }
            self.store(op, which);
        }
    }
    fn dot(&mut self, op: &Op, bound: &Bound, shader: &Shader, count: usize) {
        let wanted = (1 << count) - 1;
        self.source(bound, shader, op, 1, wanted, 0, true);
        self.source(bound, shader, op, 2, wanted, 1, true);
        let n = self.lanes;
        let (first, others) = self.out.split_at_mut(n);
        first.fill(0);
        for c in 0..count {
            for ((to, a), b) in first.iter_mut().zip(&self.a[c * n..][..n]).zip(&self.b[c * n..][..n]) {
                let term = f(*a) * f(*b);
                *to = if c == 0 { term } else { f(*to) + term }.to_bits();
            }
        }
        others.chunks_exact_mut(n).for_each(|other| other.copy_from_slice(first));
        self.store(op, 0);
    }
    /// How a value differs from that of the pixel beside it.
    fn differ(&mut self, op: &Op, bound: &Bound, shader: &Shader, down: bool, fine: bool) {
        let mask = op.operands[0].mask;
        self.source(bound, shader, op, 1, mask, 0, true);
        for (to, from) in self.out.chunks_exact_mut(4).zip(self.a.chunks_exact(4)) {
            let step = if down { 2 } else { 1 };
            let other = if down { 1 } else { 2 };
            for lane in 0..4 {
                // In fine ones each row or column has its own.
                let base = if fine { lane & other } else { 0 };
                to[lane] = (f(from[base + step]) - f(from[base])).to_bits();
            }
        }
        self.store(op, 0);
    }

    fn on_if(&self, not_zero: bool) -> impl Iterator<Item = u32> + '_ {
        // The condition is in the first component of `a`.
        self.a[..self.lanes].iter().zip(&self.on).map(move |(v, on)| on & flag((*v != 0) == not_zero))
    }

    /// Run it all; `active` says which lanes there are. Pixels come in fours,
    /// of which some may only be there for the others.
    pub fn run(&mut self, shader: &Shader, bound: &Bound, active: &[u32]) {
        self.gone.fill(0);
        self.go(shader, bound, active);
    }
    /// The same for pixels, of which only some are `inside`.
    pub fn run_pixels(&mut self, shader: &Shader, bound: &Bound, active: &[u32], inside: &[u32]) {
        self.gone.iter_mut().zip(inside).for_each(|(gone, inside)| *gone = !inside);
        self.go(shader, bound, active);
    }
    fn go(&mut self, shader: &Shader, bound: &Bound, active: &[u32]) {
        let n = self.lanes;
        self.on.copy_from_slice(active);
        if shader.stage == crate::shader::Stage::Geometry {
            self.emitted.clear();
            self.emitted.resize(n, Vec::new());
        }
        // Those that left a block or the shader before its end.
        let mut left = vec![0u32; n];
        let mut open: Vec<Open> = Vec::new();
        let mut at = 0;
        while let Some(op) = shader.ops.get(at) {
            at += 1;
            match op.code {
                31 => {
                    self.source(bound, shader, op, 0, 1, 0, false);
                    let on: Vec<u32> = self.on_if(op.not_zero).collect();
                    let outer = core::mem::replace(&mut self.on, on.clone());
                    if !any(&on) {
                        // To `else`, or past the end.
                        at = op.other;
                    }
                    open.push(Open::If { outer, on });
                }
                18 => {
                    let Some(Open::If { outer, on }) = open.last() else { return };
                    for lane in 0..n {
                        self.on[lane] = outer[lane] & !on[lane] & !left[lane];
                    }
                    if !any(&self.on) {
                        at = op.other;
                    }
                }
                21 => {
                    let Some(Open::If { outer, .. }) = open.pop() else { return };
                    self.back(&outer, &left);
                }
                48 => open.push(Open::Loop { outer: self.on.clone(), broke: vec![0; n], next: vec![0; n] }),
                22 => {
                    let Some(Open::Loop { outer, broke, next }) = open.last_mut() else { return };
                    for lane in 0..n {
                        left[lane] &= !next[lane];
                        next[lane] = 0;
                        self.on[lane] = outer[lane] & !left[lane];
                    }
                    if any(&self.on) {
                        at = op.other + 1;
                        continue;
                    }
                    for lane in 0..n {
                        left[lane] &= !broke[lane];
                    }
                    let Some(Open::Loop { outer, .. }) = open.pop() else { return };
                    self.back(&outer, &left);
                }
                76 => {
                    self.source(bound, shader, op, 0, 1, 0, false);
                    let value = self.a[..n].to_vec();
                    let other = value.iter().zip(&self.on).map(|(v, on)| on & flag(!op.cases.contains(v))).collect();
                    let outer = core::mem::replace(&mut self.on, vec![0; n]);
                    open.push(Open::Switch { outer, broke: vec![0; n], value, other });
                }
                6 | 10 => {
                    let Some(Open::Switch { outer, value, other, .. }) = open.last() else { return };
                    for lane in 0..n {
                        let here = if op.code == 10 { other[lane] } else { outer[lane] & flag(value[lane] == op.operands[0].value[0]) };
                        self.on[lane] |= here & !left[lane];
                    }
                }
                23 => {
                    let Some(Open::Switch { outer, broke, .. }) = open.pop() else { return };
                    for lane in 0..n {
                        left[lane] &= !broke[lane];
                    }
                    self.back(&outer, &left);
                }
                2 | 3 | 7 | 8 | 13 | 62 | 63 => {
                    let leaves: Vec<u32> = if matches!(op.code, 3 | 8 | 13 | 63) {
                        self.source(bound, shader, op, 0, 1, 0, false);
                        self.on_if(op.not_zero).collect()
                    } else {
                        self.on.clone()
                    };
                    if op.code == 13 {
                        // They go on, for the pixels beside them.
                        self.gone.iter_mut().zip(&leaves).for_each(|(g, l)| *g |= l);
                        continue;
                    }
                    let to = open.iter_mut().rev().find_map(|o| match (op.code, o) {
                        (2 | 3, Open::Loop { broke, .. } | Open::Switch { broke, .. }) => Some(broke),
                        (7 | 8, Open::Loop { next, .. }) => Some(next),
                        _ => None,
                    });
                    if let Some(to) = to {
                        to.iter_mut().zip(&leaves).for_each(|(t, l)| *t |= l);
                    }
                    for lane in 0..n {
                        left[lane] |= leaves[lane];
                        self.on[lane] &= !leaves[lane];
                    }
                    if open.is_empty() && !any(&self.on) {
                        return;
                    }
                }
                _ => {
                    if any(&self.on) {
                        self.op(shader, bound, op);
                    }
                }
            }
        }
    }
    fn back(&mut self, outer: &[u32], left: &[u32]) {
        for ((on, outer), left) in self.on.iter_mut().zip(outer).zip(left) {
            *on = outer & !left;
        }
    }

    fn op(&mut self, shader: &Shader, bound: &Bound, op: &Op) {
        macro_rules! one {
            (f $by:expr) => {
                self.one(op, bound, shader, true, |a| {
                    let by: fn(f32) -> f32 = $by;
                    by(f(a)).to_bits()
                })
            };
            (i $by:expr) => {
                self.one(op, bound, shader, false, $by)
            };
        }
        macro_rules! two {
            (f $by:expr) => {
                self.two(op, bound, shader, true, |a, b| {
                    let by: fn(f32, f32) -> f32 = $by;
                    by(f(a), f(b)).to_bits()
                })
            };
            (c $by:expr) => {
                self.two(op, bound, shader, true, |a, b| {
                    let by: fn(f32, f32) -> bool = $by;
                    flag(by(f(a), f(b)))
                })
            };
            (i $by:expr) => {
                self.two(op, bound, shader, false, $by)
            };
        }
        match op.code {
            0 => two!(f |a, b| a + b),
            14 => two!(f |a, b| a / b),
            56 => two!(f |a, b| a * b),
            // Of a number and none, the number.
            51 => two!(f |a, b| if a < b || b.is_nan() { a } else { b }),
            52 => two!(f |a, b| if a >= b || b.is_nan() { a } else { b }),
            24 => two!(c |a, b| a == b),
            57 => two!(c |a, b| a != b),
            49 => two!(c |a, b| a < b),
            29 => two!(c |a, b| a >= b),
            50 => self.three(op, bound, shader, true, |a, b, c| (f(a) * f(b) + f(c)).to_bits()),
            15 => self.dot(op, bound, shader, 2),
            16 => self.dot(op, bound, shader, 3),
            17 => self.dot(op, bound, shader, 4),
            54 => self.one(op, bound, shader, true, |a| a),
            25 => one!(f math::exp2),
            47 => one!(f math::log2),
            26 => one!(f |a| a - math::floor(a)),
            64 => one!(f math::round),
            65 => one!(f math::floor),
            66 => one!(f math::ceil),
            67 => one!(f math::cut),
            68 => one!(f |a| 1.0 / math::root(a)),
            75 => one!(f math::root),
            129 => one!(f |a| 1.0 / a),
            27 => self.one(op, bound, shader, true, |a| f(a) as i32 as u32),
            28 => self.one(op, bound, shader, true, |a| f(a) as u32),
            43 => one!(i |a| (a as i32 as f32).to_bits()),
            86 => one!(i |a| (a as f32).to_bits()),
            130 => self.one(op, bound, shader, true, |a| format::to_half(f(a)).into()),
            131 => one!(i |a| format::from_half(a as u16).to_bits()),
            40 => one!(i u32::wrapping_neg),
            59 => one!(i |a| !a),
            134 => one!(i u32::count_ones),
            // Counted from the end that is asked for; none is all ones.
            135 => one!(i |a| if a == 0 { u32::MAX } else { a.leading_zeros() }),
            136 => one!(i |a| if a == 0 { u32::MAX } else { a.trailing_zeros() }),
            137 => one!(i |a| {
                let a = if a >> 31 == 1 { !a } else { a };
                if a == 0 { u32::MAX } else { a.leading_zeros() }
            }),
            141 => one!(i u32::reverse_bits),
            30 => two!(i u32::wrapping_add),
            1 => two!(i |a, b| a & b),
            60 => two!(i |a, b| a | b),
            87 => two!(i |a, b| a ^ b),
            32 => two!(i |a, b| flag(a == b)),
            39 => two!(i |a, b| flag(a != b)),
            33 => two!(i |a, b| flag(a as i32 >= b as i32)),
            34 => two!(i |a, b| flag((a as i32) < b as i32)),
            79 => two!(i |a, b| flag(a < b)),
            80 => two!(i |a, b| flag(a >= b)),
            36 => two!(i |a, b| (a as i32).max(b as i32) as u32),
            37 => two!(i |a, b| (a as i32).min(b as i32) as u32),
            83 => two!(i |a, b| a.max(b)),
            84 => two!(i |a, b| a.min(b)),
            41 => two!(i |a, b| a << (b & 31)),
            42 => two!(i |a, b| (a as i32 >> (b & 31)) as u32),
            85 => two!(i |a, b| a >> (b & 31)),
            35 | 82 => self.three(op, bound, shader, false, |a, b, c| a.wrapping_mul(b).wrapping_add(c)),
            138 | 139 => {
                let signed = op.code == 139;
                self.three(op, bound, shader, false, |width, offset, v| {
                    let (width, offset) = (width & 31, offset & 31);
                    if width == 0 {
                        return 0;
                    }
                    // The bits above the field away, then down to its place.
                    let v = if width + offset < 32 { v << (32 - width - offset) } else { v };
                    let down = if width + offset < 32 { 32 - width } else { offset };
                    if signed { (v as i32 >> down) as u32 } else { v >> down }
                });
            }
            140 => {
                self.source(bound, shader, op, 4, 15, 3, false);
                let d = core::mem::take(&mut self.d);
                let n = self.lanes;
                for source in 0..3 {
                    self.source(bound, shader, op, source + 1, 15, source, false);
                }
                for at in 0..4 * n {
                    let (width, offset) = (self.a[at] & 31, self.b[at] & 31);
                    let mask = ((1u32 << width) - 1) << offset;
                    self.out[at] = self.c[at] << offset & mask | d[at] & !mask;
                }
                self.d = d;
                self.store(op, 0);
            }
            38 => self.pair(op, bound, shader, |a, b| {
                let all = i64::from(a as i32) * i64::from(b as i32);
                [(all >> 32) as u32, all as u32]
            }),
            81 => self.pair(op, bound, shader, |a, b| {
                let all = u64::from(a) * u64::from(b);
                [(all >> 32) as u32, all as u32]
            }),
            78 => self.pair(op, bound, shader, |a, b| [a.checked_div(b).unwrap_or(u32::MAX), a.checked_rem(b).unwrap_or(u32::MAX)]),
            132 => self.pair(op, bound, shader, |a, b| {
                let (sum, over) = a.overflowing_add(b);
                [sum, over.into()]
            }),
            133 => self.pair(op, bound, shader, |a, b| {
                let (rest, under) = a.overflowing_sub(b);
                [rest, under.into()]
            }),
            77 => {
                let mask = op.operands[0].mask | op.operands[1].mask;
                self.source(bound, shader, op, 2, mask, 0, true);
                for which in 0..2 {
                    let n = self.lanes;
                    for c in (0..4).filter(|c| op.operands[which].mask >> c & 1 == 1) {
                        for (to, a) in self.out[c * n..][..n].iter_mut().zip(&self.a[c * n..][..n]) {
                            let (sin, cos) = math::sin_cos(f(*a));
                            *to = if which == 0 { sin } else { cos }.to_bits();
                        }
                    }
                    self.store(op, which);
                }
            }
            55 => {
                let mask = op.operands[0].mask;
                self.source(bound, shader, op, 1, mask, 0, false);
                self.source(bound, shader, op, 2, mask, 1, true);
                self.source(bound, shader, op, 3, mask, 2, true);
                for at in 0..4 * self.lanes {
                    self.out[at] = if self.a[at] != 0 { self.b[at] } else { self.c[at] };
                }
                self.store(op, 0);
            }
            142 => {
                let mask = op.operands[0].mask | op.operands[1].mask;
                self.source(bound, shader, op, 2, mask, 0, false);
                self.source(bound, shader, op, 3, mask, 1, true);
                self.source(bound, shader, op, 4, mask, 2, true);
                for which in 0..2 {
                    for at in 0..4 * self.lanes {
                        self.out[at] = if (self.a[at] != 0) != (which == 0) { self.b[at] } else { self.c[at] };
                    }
                    self.store(op, which);
                }
            }
            11 | 122 => self.differ(op, bound, shader, false, false),
            12 | 124 => self.differ(op, bound, shader, true, false),
            123 => self.differ(op, bound, shader, false, true),
            125 => self.differ(op, bound, shader, true, true),
            69..=74 | 108 | 109 | 126..=128 => self.sample(shader, bound, op),
            45 | 46 | 163 => self.load(shader, bound, op),
            61 => self.about(shader, bound, op),
            111 => {
                // One sample is all there is.
                self.out.fill(0);
                let one = if op.controls & 1 == 1 { 1 } else { 1.0f32.to_bits() };
                self.out[..self.lanes].fill(one);
                self.store_swizzled(op, 1);
            }
            110 => {
                self.out.fill(0);
                self.store(op, 0);
            }
            121 => {
                let count = match self.view(bound, &op.operands[1]) {
                    View::Buffer(b) if b.record != 0 => b.memory.len() as u32 / b.record,
                    View::Buffer(b) => b.memory.len() as u32,
                    View::Texture(t) => t.first().width,
                    View::Nothing => 0,
                };
                self.out.fill(count);
                self.store(op, 0);
            }
            165 | 167 => self.read_words(shader, bound, op),
            164 => self.store_texel(shader, bound, op),
            166 | 168 => self.write_words(shader, bound, op),
            169..=189 => self.atomic(shader, bound, op),
            9 | 19 | 20 | 117..=119 => self.emit(op),
            _ => {}
        }
    }

    fn view<'b>(&self, bound: &'b Bound, o: &Operand) -> &'b View<'b> {
        let list = if o.file == File::Resource { &bound.resources[..] } else { bound.unordered };
        list.get(o.index[0].base as usize).unwrap_or(&View::Nothing)
    }
    /// What came of a resource goes through that operand's swizzle.
    fn store_swizzled(&mut self, op: &Op, resource: usize) {
        let swizzle = op.operands[resource].swizzle;
        if swizzle != [0, 1, 2, 3] {
            let n = self.lanes;
            let from = core::mem::take(&mut self.d);
            let old = core::mem::replace(&mut self.out, from);
            for c in 0..4 {
                self.out[c * n..][..n].copy_from_slice(&old[usize::from(swizzle[c]) * n..][..n]);
            }
            self.d = old;
        }
        self.store(op, 0);
    }
    fn four(from: &[u32], lane: usize, n: usize) -> [f32; 4] {
        core::array::from_fn(|c| f(from[c * n + lane]))
    }

    fn sample(&mut self, shader: &Shader, bound: &Bound, op: &Op) {
        let n = self.lanes;
        self.source(bound, shader, op, 1, 15, 0, true);
        let gathers_at = matches!(op.code, 127 | 128);
        let (resource, sampler) = if gathers_at { (3, 4) } else { (2, 3) };
        let extra = match op.code {
            70..=74 | 126 => Some(4),
            128 => Some(5),
            _ => None,
        };
        if gathers_at {
            self.source(bound, shader, op, 2, 3, 2, false);
        }
        if let Some(extra) = extra {
            self.source(bound, shader, op, extra, 7, 1, true);
        }
        if op.code == 73 {
            self.source(bound, shader, op, 5, 7, 2, true);
        }
        let normal = Sampler::default();
        let sampler_operand = op.operands[sampler];
        let s = bound.samplers.get(sampler_operand.index[0].base as usize).unwrap_or(&normal);
        self.out.fill(0);
        let View::Texture(texture) = self.view(bound, &op.operands[resource]) else { return self.store(op, 0) };
        for lane in 0..n {
            if self.on[lane] == 0 {
                continue;
            }
            let at = Self::four(&self.a, lane, n);
            let more = extra.map(|_| Self::four(&self.b, lane, n));
            // How the place moves over the four pixels.
            let steps = || {
                let quad = lane & !3;
                let of = |lane: usize| Self::four(&self.a, lane.min(n - 1), n);
                let (here, right, down) = (of(quad), of(quad + 1), of(quad + 2));
                [right, down].map(|to| core::array::from_fn(|c| to[c] - here[c]))
            };
            let tables = bound.tables;
            let none = f32::MIN;
            let value: [u32; 4] = match op.code {
                69 => texture.sample_over(tables, s, at, steps(), 0.0, none, op.offset, None).map(f32::to_bits),
                70 => texture.sample_over(tables, s, at, steps(), 0.0, none, op.offset, more.map(|m| m[0])).map(f32::to_bits),
                71 => texture.sample(tables, s, at, 0.0, op.offset, more.map(|m| m[0])).map(f32::to_bits),
                72 => texture.sample(tables, s, at, more.unwrap_or_default()[0] + s.bias, op.offset, None).map(f32::to_bits),
                73 => {
                    let [x, y] = [&self.b, &self.c].map(|from| core::array::from_fn(|c| f(from[c * n + lane])));
                    texture.sample_over(tables, s, at, [x, y], 0.0, none, op.offset, None).map(f32::to_bits)
                }
                74 => texture.sample_over(tables, s, at, steps(), more.unwrap_or_default()[0], none, op.offset, None).map(f32::to_bits),
                108 => {
                    let [dx, dy] = steps();
                    let lod = texture.detail(at, dx, dy) + s.bias;
                    let used = lod.max(s.least).min(s.most).clamp(0.0, texture.levels.len().saturating_sub(1) as f32);
                    [used.to_bits(), lod.to_bits(), 0, 0]
                }
                _ => {
                    let offset = if gathers_at { [self.c[lane], self.c[n + lane]].map(|v| (v << 26) as i32 >> 26) } else { [op.offset[0].into(), op.offset[1].into()] };
                    let channel = usize::from(sampler_operand.swizzle[0]);
                    texture.gather(tables, s, at, channel, offset, more.map(|m| m[0]))
                }
            };
            for (c, v) in value.into_iter().enumerate() {
                self.out[c * n + lane] = v;
            }
        }
        // A comparison has one answer for all components.
        if matches!(op.code, 70 | 71) {
            let (first, others) = self.out.split_at_mut(n);
            others.chunks_exact_mut(n).for_each(|o| o.copy_from_slice(first));
        }
        self.store_swizzled(op, resource);
    }

    /// Texels by their numbers.
    fn load(&mut self, shader: &Shader, bound: &Bound, op: &Op) {
        let n = self.lanes;
        self.source(bound, shader, op, 1, 15, 0, false);
        self.out.fill(0);
        if let View::Texture(texture) = self.view(bound, &op.operands[2]) {
            for lane in 0..n {
                if self.on[lane] == 0 {
                    continue;
                }
                let at: [i32; 4] = core::array::from_fn(|c| self.a[c * n + lane] as i32);
                let moved = |c: usize| at[c].wrapping_add(op.offset[c].into());
                // The level is last, and shader-written memory has one.
                let (x, y, z) = match (texture.dimension, texture.is_array) {
                    (Dimension::Buffer, _) => (at[0], 0, 0),
                    (Dimension::One, array) => (moved(0), 0, if array { at[1] } else { 0 }),
                    (Dimension::Two | Dimension::Cube, array) => (moved(0), moved(1), if array { at[2] } else { 0 }),
                    (Dimension::Three, _) => (moved(0), moved(1), moved(2)),
                };
                let level = if op.code == 45 && texture.dimension != Dimension::Buffer { at[3] } else { 0 };
                let level = usize::try_from(level).ok().and_then(|l| texture.levels.get(l));
                let texel = level.and_then(|level| texture.texel(bound.tables, level, x, y, z)).unwrap_or_default();
                for (c, v) in texel.into_iter().enumerate() {
                    self.out[c * n + lane] = v;
                }
            }
        }
        self.store_swizzled(op, 2);
    }
    /// How large a texture is.
    fn about(&mut self, shader: &Shader, bound: &Bound, op: &Op) {
        let n = self.lanes;
        self.source(bound, shader, op, 1, 1, 0, false);
        self.out.fill(0);
        if let View::Texture(texture) = self.view(bound, &op.operands[2]) {
            for lane in 0..n {
                let level = texture.levels.get(self.a[lane] as usize).copied().unwrap_or_default();
                let layers = if texture.dimension == Dimension::Cube { texture.layers / 6 } else { texture.layers };
                let mut sides = match texture.dimension {
                    Dimension::One | Dimension::Buffer => [level.width, 0, 0],
                    Dimension::Two | Dimension::Cube => [level.width, level.height, 0],
                    Dimension::Three => [level.width, level.height, level.depth],
                };
                let used = if texture.dimension == Dimension::One { 1 } else { 2 };
                if texture.is_array {
                    sides[used] = layers;
                }
                for c in 0..4 {
                    let (value, is_side) = if c == 3 { (texture.levels.len() as u32, false) } else { (sides[c], !(texture.is_array && c == used)) };
                    self.out[c * n + lane] = match op.controls & 3 {
                        2 => value,
                        1 if is_side => (1.0 / value as f32).to_bits(),
                        _ => (value as f32).to_bits(),
                    };
                }
            }
        }
        self.store_swizzled(op, 2);
    }

    /// Where a lane's words begin, in the memory of an operand, whose address
    /// is in the operands from `first` on: bytes, or a record and bytes in it.
    fn address(&self, record: Option<u32>, lane: usize) -> Option<usize> {
        match record {
            None => Some(self.a[lane] as usize),
            Some(record) => {
                let inside = self.b[lane];
                (inside < record).then(|| self.a[lane] as usize * record as usize + inside as usize)
            }
        }
    }
    /// How a register's memory is divided, if it is.
    fn record(&self, shader: &Shader, bound: &Bound, o: &Operand) -> Option<u32> {
        let number = o.index[0].base as usize;
        let declared = match o.file {
            File::Shared => return self.shared_records[number],
            File::Resource => shader.resources[number],
            _ => shader.unordered[number],
        };
        match (declared, self.view(bound, o)) {
            // The program's view decides; a shader made for another reads what it says.
            (Reads::Records(_), View::Buffer(b)) if b.record != 0 => Some(b.record),
            (Reads::Records(size), _) => Some(size),
            _ => None,
        }
    }
    fn word(&self, bound: &Bound, o: &Operand, at: usize) -> u32 {
        if o.file == File::Shared {
            return self.shared[o.index[0].base as usize].get(at..at.saturating_add(4)).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        }
        match self.view(bound, o) {
            View::Buffer(b) => b.get(at),
            _ => 0,
        }
    }
    fn set_word(&mut self, bound: &Bound, o: &Operand, at: usize, value: u32) {
        if o.file == File::Shared {
            if let Some(to) = self.shared[o.index[0].base as usize].get_mut(at..at.saturating_add(4)) {
                to.copy_from_slice(&value.to_le_bytes());
            }
        } else if let View::Buffer(b) = self.view(bound, o) {
            b.put(at, value);
        }
    }
    fn read_words(&mut self, shader: &Shader, bound: &Bound, op: &Op) {
        let n = self.lanes;
        let resource = if op.code == 165 { 2 } else { 3 };
        self.source(bound, shader, op, 1, 1, 0, false);
        if resource == 3 {
            self.source(bound, shader, op, 2, 1, 1, false);
        }
        let o = op.operands[resource];
        let record = if op.code == 167 { self.record(shader, bound, &o) } else { None };
        self.out.fill(0);
        for lane in (0..n).filter(|&l| self.on[l] != 0).collect::<Vec<_>>() {
            if let Some(at) = self.address(record, lane) {
                for c in 0..4 {
                    self.out[c * n + lane] = self.word(bound, &o, at.saturating_add(c * 4));
                }
            }
        }
        self.store_swizzled(op, resource);
    }
    /// Is this lane there, and may it be seen from outside?
    fn writes(&self, lane: usize) -> bool {
        self.on[lane] & !self.gone[lane] != 0
    }
    fn write_words(&mut self, shader: &Shader, bound: &Bound, op: &Op) {
        let n = self.lanes;
        let records = op.code == 168;
        self.source(bound, shader, op, 1, 1, 0, false);
        if records {
            self.source(bound, shader, op, 2, 1, 1, false);
        }
        self.source(bound, shader, op, if records { 3 } else { 2 }, 15, 2, false);
        let o = op.operands[0];
        let record = if records { self.record(shader, bound, &o) } else { None };
        for lane in 0..n {
            if !self.writes(lane) {
                continue;
            }
            if let Some(at) = self.address(record, lane) {
                for c in (0..4).filter(|c| o.mask >> c & 1 == 1) {
                    self.set_word(bound, &o, at.saturating_add(c * 4), self.c[c * n + lane]);
                }
            }
        }
    }
    fn store_texel(&mut self, shader: &Shader, bound: &Bound, op: &Op) {
        let n = self.lanes;
        self.source(bound, shader, op, 1, 15, 0, false);
        self.source(bound, shader, op, 2, 15, 1, false);
        let View::Texture(texture) = self.view(bound, &op.operands[0]) else { return };
        for lane in (0..n).filter(|&l| self.writes(l)) {
            let at: [u32; 3] = core::array::from_fn(|c| self.a[c * n + lane]);
            if let Some(cells) = texel_cells(texture, at) {
                let mut bytes = [0; 16];
                format::write(texture.format, core::array::from_fn(|c| self.b[c * n + lane]), &mut bytes);
                cells.iter().zip(bytes).for_each(|(to, b)| to.set(b));
            }
        }
    }
    fn atomic(&mut self, shader: &Shader, bound: &Bound, op: &Op) {
        let n = self.lanes;
        let returns = op.code >= 178;
        let first = usize::from(returns);
        let o = op.operands[first];
        self.out.fill(0);
        if matches!(op.code, 178 | 179) {
            // A new record's number, or that of the last one.
            if let View::Buffer(Buffer { counter: Some(counter), .. }) = self.view(bound, &o) {
                for lane in (0..n).filter(|&l| self.writes(l)).collect::<Vec<_>>() {
                    let old = counter.get();
                    let new = if op.code == 178 { old.wrapping_add(1) } else { old.wrapping_sub(1) };
                    counter.set(new);
                    self.out[lane] = if op.code == 178 { old } else { new };
                }
            }
            return self.spread(op);
        }
        self.source(bound, shader, op, first + 1, 15, 0, false);
        self.source(bound, shader, op, first + 2, 1, 1, false);
        let compares = matches!(op.code, 170 | 185);
        if compares {
            self.source(bound, shader, op, first + 3, 1, 2, false);
        }
        let record = self.record(shader, bound, &o);
        for lane in 0..n {
            if !self.writes(lane) {
                continue;
            }
            let value = self.b[lane];
            let change = |old: u32| match op.code {
                170 | 185 if old == value => self.c[lane],
                170 | 185 => old,
                169 | 181 => old & value,
                171 | 182 => old | value,
                172 | 183 => old ^ value,
                173 | 180 => old.wrapping_add(value),
                174 | 186 => (old as i32).max(value as i32) as u32,
                175 | 187 => (old as i32).min(value as i32) as u32,
                176 | 188 => old.max(value),
                177 | 189 => old.min(value),
                _ => value,
            };
            if let (true, View::Texture(texture)) = (o.file == File::Unordered, self.view(bound, &o)) {
                let at: [u32; 3] = core::array::from_fn(|c| self.a[c * n + lane]);
                if let Some([a, b, c, d]) = texel_cells(texture, at) {
                    let old = u32::from_le_bytes([a.get(), b.get(), c.get(), d.get()]);
                    let new = change(old).to_le_bytes();
                    [a, b, c, d].into_iter().zip(new).for_each(|(to, v)| to.set(v));
                    self.out[lane] = old;
                }
                continue;
            }
            let at = match record {
                None => Some(self.a[lane] as usize),
                Some(record) => {
                    let inside = self.a[n + lane];
                    (inside < record).then(|| self.a[lane] as usize * record as usize + inside as usize)
                }
            };
            if let Some(at) = at {
                let old = self.word(bound, &o, at);
                let new = change(old);
                self.set_word(bound, &o, at, new);
                self.out[lane] = old;
            }
        }
        if returns {
            self.spread(op);
        }
    }
    /// One answer for whichever component it goes to.
    fn spread(&mut self, op: &Op) {
        let (first, others) = self.out.split_at_mut(self.lanes);
        others.chunks_exact_mut(self.lanes).for_each(|o| o.copy_from_slice(first));
        self.store(op, 0);
    }

    fn emit(&mut self, op: &Op) {
        let n = self.lanes;
        let stream = op.operands.first().map_or(0, |o| o.index[0].base);
        for lane in (0..n).filter(|&l| self.on[l] != 0) {
            if !matches!(op.code, 9 | 118) {
                let vertex = (0..REGISTERS).map(|r| core::array::from_fn(|c| self.output[(r * 4 + c) * n + lane])).collect();
                self.emitted[lane].push(Emitted::Vertex(stream, vertex));
            }
            if !matches!(op.code, 19 | 117) {
                self.emitted[lane].push(Emitted::Cut(stream));
            }
        }
    }

    /// Memory a group shares is zero when it begins.
    pub fn new_group(&mut self) {
        self.shared.iter_mut().for_each(|s| s.fill(0));
    }
}

fn registers3(to: &mut [u32], from: &[u32], comps: impl Iterator<Item = (usize, usize)>, n: usize) {
    for (c, s) in comps {
        match from.get(s * n..(s + 1) * n) {
            Some(from) => to[c * n..][..n].copy_from_slice(from),
            None => to[c * n..][..n].fill(0),
        }
    }
}

/// The bytes of a texel that a shader writes.
fn texel_cells<'a>(texture: &Texture<'a>, at: [u32; 3]) -> Option<&'a [Cell<u8>]> {
    let level = texture.levels.first()?;
    let (x, y, z) = match (texture.dimension, texture.is_array) {
        (Dimension::Buffer, _) => (at[0], 0, 0),
        (Dimension::One, array) => (at[0], 0, if array { at[1] } else { 0 }),
        (Dimension::Two | Dimension::Cube, array) => (at[0], at[1], if array { at[2] } else { 0 }),
        (Dimension::Three, _) => (at[0], at[1], at[2]),
    };
    let deep = texture.dimension == Dimension::Three;
    if x >= level.width || y >= level.height || z >= if deep { level.depth } else { texture.layers } {
        return None;
    }
    let size = format::size(texture.format);
    let at = level.at + z as usize * if deep { level.slice } else { texture.layer } + y as usize * level.row + x as usize * size;
    texture.memory.get(at..at + size)
}
