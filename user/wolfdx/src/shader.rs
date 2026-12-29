//! Shaders as they are kept in files: a DXBC container with the names of what
//! goes in and out, and the tokens of shader models 4 and 5. Everything a
//! shader says is checked here once, so that running it cannot go wrong.

use alloc::{string::String, vec, vec::Vec};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// Not a container, or cut off.
    Container,
    /// It has no tokens of models 4 or 5; model 6 is another language.
    Model,
    /// A token that means nothing, or a register that was not declared.
    Token(usize),
    /// Microsoft's, but not here yet: this instruction.
    Instruction(u32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stage {
    Pixel,
    Vertex,
    Geometry,
    Hull,
    Domain,
    Compute,
}

/// One line of a signature.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Element {
    pub name: String,
    pub index: u32,
    /// What the pipeline itself knows it as; 0 if nothing.
    pub system: u32,
    /// 1: uint, 2: sint, 3: float.
    pub kind: u32,
    pub register: u32,
    pub mask: u8,
    pub stream: u32,
}

/// Where a value is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum File {
    Temp,
    Input,
    Output,
    /// Temporaries that are reached by a number worked out.
    Array,
    Immediate,
    Sampler,
    Resource,
    Constant,
    /// Constants the shader carries with it.
    Carried,
    Primitive,
    Depth,
    Null,
    Coverage,
    CoverageOut,
    ControlPoint,
    Instance,
    PatchConstant,
    InputPoint,
    OutputPoint,
    DomainPoint,
    Unordered,
    Shared,
    Thread,
    Group,
    ThreadInGroup,
    FlatThread,
    Stream,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Index {
    pub base: u32,
    /// Added to it: a component of a temporary or of an array's element.
    pub more: Option<Relative>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Relative {
    /// The array it is in, if it is not a plain temporary.
    pub array: Option<u32>,
    pub register: u32,
    pub component: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Operand {
    pub file: File,
    pub index: [Index; 2],
    /// Which components are written.
    pub mask: u8,
    /// Which are read, for each of four.
    pub swizzle: [u8; 4],
    pub negate: bool,
    pub absolute: bool,
    pub value: [u32; 4],
}

#[derive(Clone, Debug, PartialEq)]
pub struct Op {
    pub code: u32,
    pub saturate: bool,
    /// Conditions: is it what is not zero that counts?
    pub not_zero: bool,
    pub controls: u32,
    /// Whole texels beside the place that is asked for.
    pub offset: [i8; 3],
    pub operands: Vec<Operand>,
    /// Where the block this one begins or ends has its other end.
    pub other: usize,
    /// All values a `switch` has cases for.
    pub cases: Vec<u32>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Smooth {
    #[default]
    Constant,
    Linear,
    /// Linear on the screen, whatever the distance.
    Screen,
}

/// What kind of memory a resource register is declared for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reads {
    Nothing,
    /// Texels of this dimension, and of this kind (as `D3D10_SB_RESOURCE_RETURN_TYPE`).
    Typed(u8, u8),
    Raw,
    /// Records of so many bytes.
    Records(u32),
}

#[derive(Clone, Debug)]
pub struct Shader {
    pub stage: Stage,
    /// The model it was made for: 40, 41 or 50.
    pub model: u32,
    pub inputs: Vec<Element>,
    pub outputs: Vec<Element>,
    pub patch: Vec<Element>,
    pub temps: u32,
    /// How many registers each array has.
    pub arrays: Vec<u32>,
    pub carried: Vec<[u32; 4]>,
    pub ops: Vec<Op>,
    /// How a pixel shader's input registers go over a triangle, by component.
    pub smooth: [[Smooth; 4]; 32],
    /// Registers with a value of the pipeline's: which, by component.
    pub system: [[u8; 4]; 32],
    pub resources: Vec<Reads>,
    pub unordered: Vec<Reads>,
    /// Memory a compute shader's group shares: bytes, and those of a record.
    pub shared: Vec<(u32, Option<u32>)>,
    pub group: [u32; 3],
    /// Geometry: what comes in, what goes out, how many at most, how often.
    pub primitive: u32,
    pub topology: u32,
    pub most: u32,
    pub instances: u32,
    pub control_points: [u32; 2],
    pub tessellator: Tessellator,
    /// Depth and stencil are tested before the shader runs.
    pub early: bool,
    pub writes_depth: bool,
    pub discards: bool,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Tessellator {
    pub domain: u32,
    pub partitioning: u32,
    pub primitive: u32,
}

fn word(from: &[u8], at: usize) -> Option<u32> {
    from.get(at..at.checked_add(4)?).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// The parts of a container: their names and what is in them.
pub fn chunks(from: &[u8]) -> Option<Vec<([u8; 4], &[u8])>> {
    if from.get(..4)? != b"DXBC" {
        return None;
    }
    let size = word(from, 24)? as usize;
    let from = from.get(..size)?;
    let count = word(from, 28)?.min(64) as usize;
    (0..count)
        .map(|n| {
            let at = word(from, 32 + n * 4)? as usize;
            let name = from.get(at..at.checked_add(4)?)?;
            let size = word(from, at + 4)? as usize;
            Some(([name[0], name[1], name[2], name[3]], from.get(at + 8..(at + 8).checked_add(size)?)?))
        })
        .collect()
}

fn signature(from: &[u8], name: &[u8; 4]) -> Option<Vec<Element>> {
    // The later forms name a stream first, and precision last.
    let (first, size) = match name {
        b"OSG5" => (4, 28),
        b"ISG1" | b"OSG1" | b"PSG1" => (4, 32),
        _ => (0, 24),
    };
    let count = word(from, 0)? as usize;
    if count > 128 {
        return None;
    }
    (0..count)
        .map(|n| {
            let at = 8 + n * size;
            let get = |n: usize| word(from, at + first + n * 4);
            let text = from.get(get(0)? as usize..)?;
            let end = text.iter().position(|&b| b == 0)?;
            Some(Element {
                name: core::str::from_utf8(&text[..end]).ok()?.into(),
                index: get(1)?,
                system: get(2)?,
                kind: get(3)?,
                register: get(4)?,
                mask: get(5)? as u8 & 15,
                stream: if first == 0 { 0 } else { word(from, at)? },
            })
        })
        .collect()
}

/// Read and check a whole shader.
pub fn read(from: &[u8]) -> Result<Shader, Error> {
    let chunks = chunks(from).ok_or(Error::Container)?;
    let names = |wanted: &[&[u8; 4]]| {
        chunks.iter().find(|c| wanted.contains(&&c.0)).map_or(Ok(Vec::new()), |c| signature(c.1, &c.0).ok_or(Error::Container))
    };
    let (inputs, outputs, patch) = (names(&[b"ISGN", b"ISG1"])?, names(&[b"OSGN", b"OSG5", b"OSG1"])?, names(&[b"PCSG", b"PSG1"])?);
    let code = chunks.iter().find(|c| matches!(&c.0, b"SHDR" | b"SHEX")).ok_or(Error::Model)?.1;
    let tokens: Vec<u32> = code.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
    let (&[version, length], _) = tokens.split_first_chunk().ok_or(Error::Container)?;
    if !matches!(version >> 4 & 15, 4 | 5) {
        return Err(Error::Model);
    }
    let stage = match version >> 16 {
        0 => Stage::Pixel,
        1 => Stage::Vertex,
        2 => Stage::Geometry,
        3 => Stage::Hull,
        4 => Stage::Domain,
        5 => Stage::Compute,
        _ => return Err(Error::Model),
    };
    let tokens = tokens.get(2..length as usize).ok_or(Error::Container)?;
    let shader = Shader {
        stage,
        model: (version >> 4 & 15) * 10 + (version & 15),
        inputs,
        outputs,
        patch,
        temps: 0,
        arrays: Vec::new(),
        carried: Vec::new(),
        ops: Vec::new(),
        smooth: Default::default(),
        system: Default::default(),
        resources: vec![Reads::Nothing; 128],
        unordered: vec![Reads::Nothing; 8],
        shared: Vec::new(),
        group: [1; 3],
        primitive: 0,
        topology: 0,
        most: 0,
        instances: 1,
        control_points: [0; 2],
        tessellator: Tessellator::default(),
        early: false,
        writes_depth: false,
        discards: false,
    };
    Reader { tokens, at: 0, shader }.all()
}

/// How many operands an instruction has, and how many of them are written.
fn shape(code: u32) -> Option<(usize, usize)> {
    Some(match code {
        // break, continue, default, else, endif, endloop, endswitch, loop, nop, ret
        2 | 7 | 10 | 18 | 21..=23 | 48 | 58 | 62 => (0, 0),
        // emit, cut and both
        9 | 19 | 20 => (0, 0),
        // of a stream
        117..=119 => (1, 0),
        // breakc, case, continuec, discard, if, retc, switch
        3 | 6 | 8 | 13 | 31 | 63 | 76 => (1, 0),
        // derivatives, exp, frc, ftoi, ftou, ineg, itof, log, mov, not, rounds, rsq, sqrt, utof
        11 | 12 | 25..=28 | 40 | 43 | 47 | 54 | 59 | 64..=68 | 75 | 86 | 122..=125 | 129..=131 | 134..=137 | 141 | 121 | 111 => (2, 1),
        // add, and, div, dots, comparisons, integers, min, max, mul, or, xor, shifts
        0 | 1 | 14..=17 | 24 | 29 | 30 | 32..=34 | 36 | 37 | 39 | 41 | 42 | 49 | 51 | 52 | 56 | 57 | 60 | 79 | 80 | 83..=85 | 87 => (3, 1),
        // imad, mad, movc, umad, ubfe, ibfe
        35 | 50 | 55 | 82 | 138 | 139 => (4, 1),
        // imul, umul, udiv
        38 | 81 | 78 => (4, 2),
        // uaddc, usubb
        132 | 133 => (4, 2),
        // sincos
        77 => (3, 2),
        // bfi, swapc
        140 => (5, 1),
        142 => (5, 2),
        // ld, resinfo; ld_ms, lod, gather4, sample
        45 | 61 => (3, 1),
        46 | 69 | 108 | 109 => (4, 1),
        110 => (3, 1),
        // sample with a comparison, a level or a bias; gather4_c, gather4_po
        70..=72 | 74 | 126 | 127 => (5, 1),
        73 | 128 => (6, 1),
        // ld_uav_typed, store_uav_typed, ld_raw, store_raw, ld_structured, store_structured
        163 => (3, 1),
        164 => (3, 0),
        165 => (3, 1),
        166 => (3, 0),
        167 => (4, 1),
        168 => (4, 0),
        // atomics, without and with what was there before; append and consume
        169 | 171..=177 => (3, 0),
        170 => (4, 0),
        178 | 179 => (2, 1),
        180..=184 | 186..=189 => (4, 1),
        185 => (5, 1),
        // sync
        190 => (0, 0),
        _ => return None,
    })
}

struct Reader<'a> {
    tokens: &'a [u32],
    at: usize,
    shader: Shader,
}

impl Reader<'_> {
    fn next(&mut self) -> Result<u32, Error> {
        let token = *self.tokens.get(self.at).ok_or(Error::Token(self.at))?;
        self.at += 1;
        Ok(token)
    }
    fn bad<T>(&self) -> Result<T, Error> {
        Err(Error::Token(self.at))
    }

    fn all(mut self) -> Result<Shader, Error> {
        while self.at < self.tokens.len() {
            let begin = self.at;
            let first = self.next()?;
            let code = first & 0x7ff;
            // Data of the shader's own says its length in a word of its own.
            let length = if code == 53 { self.next()? } else { first >> 24 & 0x7f } as usize;
            let end = begin.checked_add(length).filter(|&e| length != 0 && e <= self.tokens.len() && e >= self.at);
            let Some(end) = end else { return self.bad() };
            // Nothing is read past the instruction's own end.
            let whole = core::mem::replace(&mut self.tokens, &[]);
            self.tokens = &whole[..end];
            if code == 53 {
                // An immediate constant buffer; comments and the like are not needed.
                if first >> 11 == 3 {
                    let rows = whole[self.at..end].as_chunks::<4>();
                    if !rows.1.is_empty() || rows.0.len() > 4096 {
                        return self.bad();
                    }
                    self.shader.carried = rows.0.into();
                }
            } else if (88..=106).contains(&code) || (143..=162).contains(&code) || code == 113 {
                self.declare(code, first)?;
            } else {
                self.op(code, first)?;
                if self.at != end {
                    return self.bad();
                }
            }
            self.tokens = whole;
            self.at = end;
        }
        self.blocks()?;
        self.shader.discards = self.shader.ops.iter().any(|o| o.code == 13);
        Ok(self.shader)
    }

    fn operand(&mut self) -> Result<Operand, Error> {
        let first = self.next()?;
        let count = first & 3;
        let (mask, swizzle) = match (count, first >> 2 & 3) {
            (0, _) => (0, [0; 4]),
            (1, _) => (1, [0; 4]),
            (2, 0) => ((first >> 4 & 15) as u8, [0, 1, 2, 3]),
            (2, 1) => (15, core::array::from_fn(|n| (first >> (4 + 2 * n) & 3) as u8)),
            (2, 2) => (1 << (first >> 4 & 3), [(first >> 4 & 3) as u8; 4]),
            _ => return self.bad(),
        };
        let (mut negate, mut absolute) = (false, false);
        let mut more = first >> 31 == 1;
        while more {
            let extended = self.next()?;
            if extended & 63 == 1 {
                negate = extended >> 6 & 1 == 1;
                absolute = extended >> 7 & 1 == 1;
            }
            more = extended >> 31 == 1;
        }
        let file = match first >> 12 & 0xff {
            0 => File::Temp,
            1 => File::Input,
            2 => File::Output,
            3 => File::Array,
            4 => File::Immediate,
            6 => File::Sampler,
            7 => File::Resource,
            8 => File::Constant,
            9 => File::Carried,
            11 => File::Primitive,
            12 | 38 | 39 => File::Depth,
            13 => File::Null,
            15 => File::CoverageOut,
            16 => File::Stream,
            22 => File::ControlPoint,
            23 | 24 | 37 => File::Instance,
            25 => File::InputPoint,
            26 => File::OutputPoint,
            27 => File::PatchConstant,
            28 => File::DomainPoint,
            30 => File::Unordered,
            31 => File::Shared,
            32 => File::Thread,
            33 => File::Group,
            34 => File::ThreadInGroup,
            35 => File::Coverage,
            36 => File::FlatThread,
            _ => return self.bad(),
        };
        let mut value = [0; 4];
        if file == File::Immediate {
            if count == 1 {
                value = [self.next()?; 4];
            } else {
                for one in &mut value {
                    *one = self.next()?;
                }
            }
        }
        let dimensions = first >> 20 & 3;
        let mut index = [Index::default(); 2];
        for n in 0..dimensions as usize {
            let kind = first >> (22 + 3 * n) & 7;
            let mut one = Index::default();
            match kind {
                0 | 3 => one.base = self.next()?,
                2 => {}
                _ => return self.bad(),
            }
            if kind >= 2 {
                let by = self.operand()?;
                let component = by.swizzle[0];
                one.more = Some(match by.file {
                    File::Temp if by.index[0].more.is_none() => Relative { array: None, register: by.index[0].base, component },
                    File::Array if by.index[1].more.is_none() => Relative { array: Some(by.index[0].base), register: by.index[1].base, component },
                    _ => return self.bad(),
                });
            }
            // Only the declarations of model 5.1 have three.
            match index.get_mut(n) {
                Some(to) => *to = one,
                None => return self.bad(),
            }
        }
        let operand = Operand { file, index, mask, swizzle, negate, absolute, value };
        self.check(&operand)?;
        Ok(operand)
    }

    /// Is every register that is named directly there? Those that are reached
    /// by a number worked out are looked at when it is known.
    fn check(&self, o: &Operand) -> Result<(), Error> {
        let s = &self.shader;
        for more in o.index.iter().filter_map(|i| i.more) {
            let there = match more.array {
                None => more.register < s.temps,
                Some(array) => s.arrays.get(array as usize).is_some_and(|&n| more.register < n),
            };
            if !there {
                return self.bad();
            }
        }
        let [first, second] = o.index;
        let fine = match o.file {
            File::Temp => first.more.is_none() && first.base < s.temps,
            File::Array => first.more.is_none() && s.arrays.get(first.base as usize).is_some_and(|&n| second.more.is_some() || second.base < n),
            // Vertices and their registers in later stages.
            File::Input if matches!(s.stage, Stage::Geometry | Stage::Hull | Stage::Domain) => first.base < 32 && second.base < 32,
            File::Input | File::Output | File::PatchConstant => first.base < 32,
            File::InputPoint | File::OutputPoint => first.base < 32 && second.base < 32,
            File::Constant => first.more.is_none() && first.base < 14,
            File::Sampler => first.more.is_none() && first.base < 16,
            File::Resource => first.more.is_none() && first.base < 128,
            File::Unordered => first.more.is_none() && first.base < 8,
            File::Shared => first.more.is_none() && (first.base as usize) < s.shared.len(),
            _ => true,
        };
        if fine { Ok(()) } else { self.bad() }
    }

    fn declare(&mut self, code: u32, first: u32) -> Result<(), Error> {
        let controls = first >> 11 & 0x1fff;
        match code {
            88 | 156 => {
                let o = self.operand()?;
                let returns = self.next()?;
                let reads = Reads::Typed((controls & 31) as u8, (returns & 15) as u8);
                self.memory(&o, reads);
            }
            157 | 161 => {
                let o = self.operand()?;
                self.memory(&o, Reads::Raw);
            }
            158 | 162 => {
                let o = self.operand()?;
                let size = self.next()?;
                if size == 0 || size % 4 != 0 || size > 2048 {
                    return self.bad();
                }
                self.memory(&o, Reads::Records(size));
            }
            159 | 160 => {
                // The register it declares is not there yet.
                self.next()?;
                let number = self.next()? as usize;
                let (bytes, record) = if code == 159 {
                    (self.next()?, None)
                } else {
                    let (size, count) = (self.next()?, self.next()?);
                    let Some(bytes) = size.checked_mul(count).filter(|_| size != 0 && size % 4 == 0) else { return self.bad() };
                    (bytes, Some(size))
                };
                if number != self.shader.shared.len() || bytes > 32768 {
                    return self.bad();
                }
                self.shader.shared.push((bytes.next_multiple_of(4), record));
            }
            // Inputs: plain, or a value of the pipeline's, or for pixels.
            95..=100 => {
                let o = self.operand()?;
                let place = if o.file == File::Input { o.index[if self.shader.stage == Stage::Geometry { 1 } else { 0 }].base as usize } else { 32 };
                let system = if matches!(code, 96 | 97 | 99 | 100) { self.next()? as u8 } else { 0 };
                if place < 32 {
                    let smooth = match first >> 11 & 15 {
                        1 => Smooth::Constant,
                        4 | 5 | 7 => Smooth::Screen,
                        _ => Smooth::Linear,
                    };
                    for n in (0..4).filter(|n| o.mask >> n & 1 == 1) {
                        if code >= 98 {
                            self.shader.smooth[place][n] = smooth;
                        }
                        if system != 0 {
                            self.shader.system[place][n] = system;
                        }
                    }
                }
            }
            101..=103 => {
                let o = self.operand()?;
                self.shader.writes_depth |= o.file == File::Depth;
            }
            104 => {
                self.shader.temps = self.next()?;
                if self.shader.temps > 4096 {
                    return self.bad();
                }
            }
            105 => {
                let (number, count) = (self.next()? as usize, self.next()?);
                let held: u32 = self.shader.arrays.iter().sum();
                if number > 1024 || count > 4096 - held.min(4096) {
                    return self.bad();
                }
                if self.shader.arrays.len() <= number {
                    self.shader.arrays.resize(number + 1, 0);
                }
                self.shader.arrays[number] = count;
            }
            106 => self.shader.early = first >> 13 & 1 == 1,
            92 => self.shader.topology = controls & 0x7f,
            93 => self.shader.primitive = controls & 0x3f,
            94 => {
                self.shader.most = self.next()?;
                if self.shader.most > 1024 {
                    return self.bad();
                }
            }
            147 => self.shader.control_points[0] = controls & 0x3f,
            148 => self.shader.control_points[1] = controls & 0x3f,
            149 => self.shader.tessellator.domain = controls & 3,
            150 => self.shader.tessellator.partitioning = controls & 7,
            151 => self.shader.tessellator.primitive = controls & 7,
            153 | 154 => {
                let count = self.next()?;
                self.shader.instances = count;
            }
            155 => {
                for n in 0..3 {
                    self.shader.group[n] = self.next()?;
                }
                let [x, y, z] = self.shader.group.map(u64::from);
                if !(1..=1024).contains(&(x.min(1 << 16) * y.min(1 << 16) * z.min(1 << 16))) {
                    return self.bad();
                }
            }
            // Constant buffers, samplers, ranges, streams, the most a factor
            // may be: nothing that is not known when it is used.
            89..=91 | 143 | 152 => {}
            // Interfaces, and phases of a hull shader.
            _ => return Err(Error::Instruction(code)),
        }
        Ok(())
    }
    fn memory(&mut self, o: &Operand, reads: Reads) {
        let list = if o.file == File::Resource { &mut self.shader.resources } else { &mut self.shader.unordered };
        if let Some(to) = list.get_mut(o.index[0].base as usize) {
            *to = reads;
        }
    }

    fn op(&mut self, code: u32, first: u32) -> Result<(), Error> {
        let (count, written) = shape(code).ok_or(Error::Instruction(code))?;
        let mut offset = [0; 3];
        let mut more = first >> 31 == 1;
        while more {
            let extended = self.next()?;
            if extended & 63 == 1 {
                offset = [9, 13, 17].map(|at| ((extended >> at & 15) as i8) << 4 >> 4);
            }
            more = extended >> 31 == 1;
        }
        let mut operands = Vec::with_capacity(count);
        for n in 0..count {
            let o = self.operand()?;
            let may = match o.file {
                File::Temp | File::Array | File::Null => true,
                File::Output | File::Depth | File::CoverageOut | File::OutputPoint | File::PatchConstant => n < written,
                _ => n >= written,
            };
            if !may {
                return self.bad();
            }
            operands.push(o);
        }
        // Samplers and memory are where they belong and nowhere else.
        let place = |n: usize| operands.get(n).map(|o: &Operand| o.file);
        let (resource, sampler, unordered) = match code {
            45 | 46 | 61 | 111 | 121 => (Some(if matches!(code, 111 | 121) { 1 } else { 2 }), None, None),
            110 => (Some(1), None, None),
            69..=74 | 108 | 109 | 126 => (Some(2), Some(3), None),
            127 | 128 => (Some(3), Some(4), None),
            163 | 165 => (None, None, Some(2)),
            167 => (None, None, Some(3)),
            164 | 166 | 168..=177 => (None, None, Some(0)),
            178..=189 => (None, None, Some(1)),
            _ => (None, None, None),
        };
        for (n, o) in operands.iter().enumerate() {
            let fine = match o.file {
                File::Sampler => sampler == Some(n),
                File::Resource => resource == Some(n) || matches!(code, 165 | 167) && unordered == Some(n),
                File::Unordered => unordered == Some(n) || matches!(code, 61 | 121) && resource == Some(n),
                File::Shared => unordered == Some(n) && !matches!(code, 163 | 164 | 178 | 179),
                _ => true,
            };
            if !fine {
                return self.bad();
            }
        }
        let given = |n: Option<usize>, kinds: &[File]| n.is_none_or(|n| place(n).is_some_and(|f| kinds.contains(&f)));
        if !given(resource, &[File::Resource, File::Unordered]) || !given(sampler, &[File::Sampler]) || !given(unordered, &[File::Unordered, File::Shared, File::Resource]) {
            return self.bad();
        }
        self.shader.ops.push(Op {
            code,
            saturate: first >> 13 & 1 == 1,
            not_zero: first >> 18 & 1 == 1,
            controls: first >> 11 & 0x1fff,
            offset,
            operands,
            other: 0,
            cases: Vec::new(),
        });
        Ok(())
    }

    /// Find both ends of every block.
    fn blocks(&mut self) -> Result<(), Error> {
        let ops = &mut self.shader.ops;
        let mut open: Vec<usize> = Vec::new();
        for at in 0..ops.len() {
            let within = |open: &[usize], codes: &[u32], ops: &[Op]| open.iter().any(|&o| codes.contains(&ops[o].code));
            let fine = match ops[at].code {
                31 | 48 | 76 => {
                    open.push(at);
                    open.len() <= 64
                }
                // else
                18 => match open.pop().filter(|&o| ops[o].code == 31) {
                    Some(begin) => {
                        ops[begin].other = at;
                        open.push(at);
                        true
                    }
                    None => false,
                },
                21..=23 => match open.pop() {
                    Some(begin) if matches!((ops[begin].code, ops[at].code), (31 | 18, 21) | (48, 22) | (76, 23)) => {
                        ops[begin].other = at;
                        ops[at].other = begin;
                        true
                    }
                    _ => false,
                },
                6 | 10 => match open.last().copied().filter(|&o| ops[o].code == 76) {
                    Some(begin) => {
                        if ops[at].code == 6 {
                            let o = ops[at].operands[0];
                            let value = o.value[0];
                            ops[begin].cases.push(value);
                            o.file == File::Immediate
                        } else {
                            true
                        }
                    }
                    None => false,
                },
                2 | 3 => within(&open, &[48, 76], ops),
                7 | 8 => within(&open, &[48], ops),
                _ => true,
            };
            if !fine {
                return Err(Error::Token(at));
            }
        }
        if open.is_empty() { Ok(()) } else { Err(Error::Token(ops.len())) }
    }
}
