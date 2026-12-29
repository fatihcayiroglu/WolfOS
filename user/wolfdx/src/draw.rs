//! From vertices to pixels: Direct3D 11's pipeline between and round the
//! shaders. The numbers of states are Direct3D's own.

use alloc::{vec, vec::Vec};
use core::cell::Cell;

use crate::format::{self, Seen, Tables};
use crate::math;
use crate::run::{Bound, Emitted, Machine};
use crate::shader::{Element, Shader, Smooth, Stage};
use crate::texture::{Memory, holds};

pub struct Program<'a> {
    pub shader: &'a Shader,
    pub bound: Bound<'a>,
}

/// One thing that is read for each vertex, or for each instance.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Attribute {
    pub register: u32,
    pub format: u32,
    pub slot: usize,
    pub offset: u32,
    /// 0: every vertex has its own; else so many instances share one.
    pub instances: Option<u32>,
}
#[derive(Clone, Copy, Default)]
pub struct Stream<'a> {
    pub memory: Memory<'a>,
    pub stride: u32,
    pub offset: u32,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub near: f32,
    pub far: f32,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rectangle {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Raster {
    pub wireframe: bool,
    /// 1: none, 2: front, 3: back.
    pub cull: u32,
    pub front_counter_clockwise: bool,
    pub bias: i32,
    pub bias_most: f32,
    pub bias_slope: f32,
    pub depth_clip: bool,
    pub scissor: bool,
}
impl Default for Raster {
    fn default() -> Self {
        Self { wireframe: false, cull: 3, front_counter_clockwise: false, bias: 0, bias_most: 0.0, bias_slope: 0.0, depth_clip: true, scissor: false }
    }
}
/// What becomes of the stencil if its test fails, the depth's does, or neither.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Face {
    pub fail: u32,
    pub depth_fail: u32,
    pub pass: u32,
    pub comparison: u32,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DepthStencil {
    pub depth: bool,
    pub write: bool,
    pub comparison: u32,
    pub stencil: bool,
    pub read_mask: u8,
    pub write_mask: u8,
    pub front: Face,
    pub back: Face,
}
impl Default for DepthStencil {
    fn default() -> Self {
        let face = Face { fail: 1, depth_fail: 1, pass: 1, comparison: 8 };
        Self { depth: true, write: true, comparison: 2, stencil: false, read_mask: 255, write_mask: 255, front: face, back: face }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Blend {
    pub on: bool,
    /// Source, destination and operation, for colours and for alpha.
    pub colour: [u32; 3],
    pub alpha: [u32; 3],
    pub mask: u8,
    /// An operation on bits instead of all that.
    pub logic: Option<u32>,
}
impl Default for Blend {
    fn default() -> Self {
        Self { on: false, colour: [2, 1, 1], alpha: [2, 1, 1], mask: 15, logic: None }
    }
}
/// One level of one layer that is drawn in; more layers follow in `layer`
/// bytes each.
#[derive(Clone, Copy)]
pub struct Target<'a> {
    pub memory: Memory<'a>,
    pub format: u32,
    pub at: usize,
    pub width: u32,
    pub height: u32,
    pub row: usize,
    pub layer: usize,
    pub layers: u32,
}
impl Target<'_> {
    fn place(&self, x: u32, y: u32, layer: u32, size: usize) -> Option<usize> {
        (x < self.width && y < self.height && layer < self.layers).then(|| self.at + layer as usize * self.layer + y as usize * self.row + x as usize * size)
    }
}

/// Vertices that go to memory instead of, or beside, being drawn.
pub struct Capture<'a> {
    /// Which stream, register, first component, how many, and which memory;
    /// no register leaves room.
    pub entries: Vec<(u32, Option<u32>, u8, u8, usize)>,
    pub strides: [u32; 4],
    /// Memory, and how far it is full.
    pub targets: [Option<(Memory<'a>, &'a Cell<usize>)>; 4],
    /// The stream that is also drawn.
    pub drawn: Option<u32>,
}

pub struct Pipeline<'a> {
    pub tables: &'a Tables,
    pub vertex: Program<'a>,
    pub geometry: Option<Program<'a>>,
    pub pixel: Option<Program<'a>>,
    pub capture: Option<Capture<'a>>,
    pub attributes: Vec<Attribute>,
    pub streams: Vec<Stream<'a>>,
    /// Memory, and bytes of an index.
    pub indices: Option<(Memory<'a>, usize)>,
    pub topology: u32,
    pub raster: Raster,
    pub viewports: Vec<Viewport>,
    pub scissors: Vec<Rectangle>,
    pub depth_stencil: DepthStencil,
    pub stencil: u8,
    pub blends: [Blend; 8],
    pub factor: [f32; 4],
    pub to_coverage: bool,
    pub sample_mask: u32,
    pub targets: Vec<Option<Target<'a>>>,
    pub depth: Option<Target<'a>>,
    /// What is in the depth's or the stencil's memory must stay.
    pub depth_kept: bool,
    pub stencil_kept: bool,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Draw {
    pub count: u32,
    pub first: u32,
    /// Added to every index.
    pub base: i32,
    pub instances: u32,
    pub first_instance: u32,
}
/// What programs may ask how much there was of.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Counts {
    pub vertices: u64,
    pub primitives: u64,
    pub vertex_runs: u64,
    pub geometry_runs: u64,
    pub compute_runs: u64,
    pub geometry_primitives: u64,
    pub clipper_in: u64,
    pub clipper_out: u64,
    pub pixel_runs: u64,
    pub samples: u64,
    /// For each stream, how many went to memory and how many wanted to.
    pub captured: [[u64; 2]; 4],
}

const LANES: usize = 64;
const REGISTERS: usize = 32;
/// All of a vertex's registers.
type Vertex = [[f32; 4]; REGISTERS];

/// The vertices of a primitive, by number, of which some only say what is
/// beside it.
type Primitive = ([u32; 6], u8);

/// Take a strip or a list apart. `at` gives the number of the n-th vertex, or
/// nothing where a strip is cut.
fn primitives(topology: u32, count: u32, at: impl Fn(u32) -> Option<u32>, mut out: impl FnMut(Primitive)) {
    let (size, strip) = match topology {
        1 => (1, false),
        2 => (2, false),
        3 => (2, true),
        4 => (3, false),
        5 => (3, true),
        10 => (4, false),
        11 => (4, true),
        12 => (6, false),
        13 => (6, true),
        _ => return,
    };
    let mut run: Vec<u32> = Vec::new();
    // Which one of its strip it is.
    let mut number = 0;
    for n in 0..count {
        let Some(vertex) = at(n) else {
            if strip {
                finish(topology, &run, &mut out);
            }
            run.clear();
            number = 0;
            continue;
        };
        run.push(vertex);
        match (topology, run.len()) {
            (3, 2) => {
                out(([run[0], run[1], 0, 0, 0, 0], 2));
                run.remove(0);
            }
            (5, 3) => {
                // Every second one is turned, so that all face the same way.
                let [a, b, c] = [run[0], run[1], run[2]];
                out((if number % 2 == 0 { [a, b, c, 0, 0, 0] } else { [a, c, b, 0, 0, 0] }, 3));
                number += 1;
                run.remove(0);
            }
            (11, 4) => {
                out(([run[0], run[1], run[2], run[3], 0, 0], 4));
                run.remove(0);
            }
            // With what is beside each, it is known only at the end.
            (13, _) => {}
            (_, have) if !strip && have == size => {
                let mut all = [0; 6];
                all[..size].copy_from_slice(&run);
                out((all, size as u8));
                run.clear();
            }
            _ => {}
        }
    }
    if strip {
        finish(topology, &run, &mut out);
    }
}
/// Triangles of a strip with those beside them: Direct3D's own order.
fn finish(topology: u32, run: &[u32], out: &mut impl FnMut(Primitive)) {
    if topology != 13 || run.len() < 6 {
        return;
    }
    let count = (run.len() - 4) / 2;
    for n in 0..count {
        let i = 2 * n;
        let last = n == count - 1;
        let before = if n == 0 { 1 } else { i - 2 };
        let all = if n % 2 == 0 {
            [i, before, i + 2, if last { i + 5 } else { i + 6 }, i + 4, i + 3]
        } else {
            [i, i + 3, i + 4, if last { i + 5 } else { i + 6 }, i + 2, before]
        };
        out((all.map(|at| run[at]), 6));
    }
}

/// How the pipeline knows a register's component.
fn find(outputs: &[Element], system: u32) -> Option<(usize, usize)> {
    outputs.iter().find(|e| e.system == system && e.register < 32).map(|e| (e.register as usize, e.mask.trailing_zeros() as usize))
}
/// Every component of that kind: distances to clip or to cull by.
fn distances(outputs: &[Element], system: u32) -> Vec<(usize, usize)> {
    let mut all: Vec<_> = outputs.iter().filter(|e| e.system == system && e.register < 32).collect();
    all.sort_by_key(|e| (e.index, e.register));
    all.iter().flat_map(|e| (0..4).filter(|c| e.mask >> c & 1 == 1).map(|c| (e.register as usize, c))).collect()
}

/// Where the rasterizer finds what it needs in the vertices it gets.
struct Known {
    position: usize,
    /// The stream of vertices that is drawn.
    drawn: Option<u32>,
    clip: Vec<(usize, usize)>,
    cull: Vec<(usize, usize)>,
    layer: Option<(usize, usize)>,
    viewport: Option<(usize, usize)>,
    /// The registers a pixel shader reads, and how each component goes.
    used: Vec<(usize, [Smooth; 4])>,
}

pub fn draw(pipeline: &Pipeline, call: Draw, counts: &mut Counts) {
    let last = pipeline.geometry.as_ref().map_or(pipeline.vertex.shader, |g| g.shader);
    let position = find(&last.outputs, 1);
    if position.is_none() && pipeline.capture.is_none() {
        return;
    }
    let used = pipeline.pixel.as_ref().map_or(Vec::new(), |p| {
        let named = |r: usize| p.shader.inputs.iter().any(|e| e.register as usize == r);
        (0..REGISTERS).filter(|&r| named(r)).map(|r| (r, p.shader.smooth[r])).collect()
    });
    let known = Known {
        position: position.map_or(0, |p| p.0),
        drawn: if position.is_none() { None } else { pipeline.capture.as_ref().map_or(Some(0), |c| c.drawn) },
        clip: distances(&last.outputs, 2),
        cull: distances(&last.outputs, 3),
        layer: find(&last.outputs, 4),
        viewport: find(&last.outputs, 5),
        used,
    };
    let mut pixels = Pixels::new(pipeline, &known, counts);
    let mut vertices = Machine::new(pipeline.vertex.shader, LANES, 1);
    let mut geometry = pipeline.geometry.as_ref().map(|g| Machine::new(g.shader, 16, 6));
    // A cut is the largest number an index can be.
    let index = |n: u32| match pipeline.indices {
        None => Some(n),
        Some((memory, size)) => {
            let at = (call.first as usize).saturating_add(n as usize).saturating_mul(size);
            let value = memory.get(at..at.saturating_add(size)).map_or(0, |b| b.iter().rev().fold(0u32, |all, b| all << 8 | u32::from(b.get())));
            (value != if size == 2 { 0xffff } else { u32::MAX } || matches!(pipeline.topology, 1 | 2 | 4 | 10 | 12)).then_some(value)
        }
    };
    for instance in 0..call.instances {
        let mut some: Vec<Primitive> = Vec::new();
        let mut number = 0;
        let mut go = |some: &mut Vec<Primitive>, pixels: &mut Pixels| {
            batch(pipeline, call, instance, some, &mut number, &mut vertices, geometry.as_mut(), pixels);
            some.clear();
        };
        pixels.counts.vertices += u64::from(call.count);
        primitives(pipeline.topology, call.count, index, |one| {
            some.push(one);
            if some.len() == 512 {
                go(&mut some, &mut pixels);
            }
        });
        go(&mut some, &mut pixels);
    }
    pixels.flush();
}

/// Shade the vertices of these primitives, each once, and draw them.
#[allow(clippy::too_many_arguments, reason = "all of one draw's state")]
fn batch(pipeline: &Pipeline, call: Draw, instance: u32, some: &[Primitive], number: &mut u32, machine: &mut Machine, geometry: Option<&mut Machine>, pixels: &mut Pixels) {
    let mut wanted: Vec<u32> = some.iter().flat_map(|(all, size)| &all[..usize::from(*size)]).copied().collect();
    wanted.sort_unstable();
    wanted.dedup();
    pixels.counts.primitives += some.len() as u64;
    pixels.counts.vertex_runs += wanted.len() as u64;
    let mut shaded: Vec<Vertex> = Vec::with_capacity(wanted.len());
    let shader = pipeline.vertex.shader;
    for ids in wanted.chunks(LANES) {
        for a in &pipeline.attributes {
            let stream = pipeline.streams.get(a.slot).copied().unwrap_or_default();
            let size = format::size(a.format);
            for (lane, &id) in ids.iter().enumerate() {
                let place = match a.instances {
                    None => if pipeline.indices.is_some() { id.wrapping_add_signed(call.base) } else { id.wrapping_add(call.first) },
                    Some(0) => call.first_instance,
                    Some(rate) => call.first_instance.wrapping_add(instance / rate),
                };
                let at = u64::from(place) * u64::from(stream.stride) + u64::from(stream.offset) + u64::from(a.offset);
                let mut bytes = [0; 16];
                let value = match usize::try_from(at).ok().and_then(|at| stream.memory.get(at..at.checked_add(size)?)) {
                    Some(cells) => {
                        bytes.iter_mut().zip(cells).for_each(|(b, c)| *b = c.get());
                        format::read(a.format, &bytes[..size.max(4)], pipeline.tables)
                    }
                    None => [0; 4],
                };
                for (c, v) in value.into_iter().enumerate() {
                    machine.input[(a.register as usize * 4 + c) * LANES + lane] = v;
                }
            }
        }
        for (r, c, system) in systems(shader) {
            for (lane, &id) in ids.iter().enumerate() {
                machine.input[(r * 4 + c) * LANES + lane] = match system {
                    6 => id,
                    8 => instance,
                    _ => 0,
                };
            }
        }
        machine.run(shader, &pipeline.vertex.bound, &active(ids.len()));
        for lane in 0..ids.len() {
            shaded.push(core::array::from_fn(|r| core::array::from_fn(|c| f32::from_bits(machine.output[(r * 4 + c) * LANES + lane]))));
        }
    }
    let of = |id: u32| &shaded[wanted.binary_search(&id).unwrap_or(0)];
    let (Some(program), Some(machine)) = (&pipeline.geometry, geometry) else {
        for (all, size) in some {
            // Those that are beside it are only for a geometry shader.
            let all: &[u32] = match size {
                4 => &all[1..3],
                6 => &[all[0], all[2], all[4]],
                size => &all[..usize::from(*size)],
            };
            let mut vertices = [&shaded[0]; 3];
            vertices.iter_mut().zip(all).for_each(|(v, id)| *v = of(*id));
            pixels.given(0, &vertices[..all.len()], *number);
            *number += 1;
        }
        return;
    };
    let shader = program.shader;
    let lanes = machine.lanes;
    for some in some.chunks(lanes) {
        for (lane, (all, size)) in some.iter().enumerate() {
            for (v, id) in all[..usize::from(*size)].iter().enumerate() {
                for (r, register) in of(*id).iter().enumerate() {
                    for (c, value) in register.iter().enumerate() {
                        machine.input[((v * REGISTERS + r) * 4 + c) * lanes + lane] = value.to_bits();
                    }
                }
            }
            machine.primitive[lane] = *number + lane as u32;
        }
        let mut given: Vec<Vec<Emitted>> = vec![Vec::new(); some.len()];
        for instance in 0..shader.instances.clamp(1, 32) {
            machine.instance.fill(instance);
            machine.run(shader, &program.bound, &active(some.len())[..lanes]);
            pixels.counts.geometry_runs += some.len() as u64;
            given.iter_mut().zip(&mut machine.emitted).for_each(|(all, one)| {
                all.append(one);
                all.push(Emitted::Cut(0));
            });
        }
        for (lane, given) in given.into_iter().enumerate() {
            let mut strip: Vec<Vertex> = Vec::new();
            let mut turned = false;
            let size = match shader.topology {
                1 => 1,
                3 => 2,
                _ => 3,
            };
            for one in given {
                match one {
                    // The others have points only.
                    Emitted::Vertex(stream @ 1.., registers) => {
                        let vertex: Vertex = core::array::from_fn(|r| registers[r].map(f32::from_bits));
                        pixels.given(stream, &[&vertex], *number + lane as u32);
                    }
                    Emitted::Vertex(0, registers) => {
                        strip.push(core::array::from_fn(|r| registers[r].map(f32::from_bits)));
                        if strip.len() < size {
                            continue;
                        }
                        pixels.counts.geometry_primitives += 1;
                        let number = *number + lane as u32;
                        match strip.as_slice() {
                            [a, b, c] if turned => pixels.given(0, &[a, c, b], number),
                            [a, b, c] => pixels.given(0, &[a, b, c], number),
                            [a, b] => pixels.given(0, &[a, b], number),
                            all => pixels.given(0, &[&all[0]], number),
                        }
                        turned = !turned;
                        strip.remove(0);
                    }
                    Emitted::Cut(0) => {
                        strip.clear();
                        turned = false;
                    }
                    _ => {}
                }
            }
        }
        *number += some.len() as u32;
    }
}
fn active(count: usize) -> [u32; LANES] {
    core::array::from_fn(|n| if n < count { u32::MAX } else { 0 })
}
/// The components of a shader's inputs that the pipeline gives.
fn systems(shader: &Shader) -> Vec<(usize, usize, u8)> {
    let mut all = Vec::new();
    for (r, register) in shader.system.iter().enumerate() {
        all.extend(register.iter().enumerate().filter(|(_, s)| **s != 0).map(|(c, s)| (r, c, *s)));
    }
    all
}

/// What the pixels of a primitive have in common.
struct Whole {
    /// The first vertex's values, and how the second's and third's differ.
    values: [Vertex; 3],
    number: u32,
    front: bool,
    layer: u32,
    /// Between which depths its viewport is.
    range: [f32; 2],
}

/// Pixels that wait to be shaded together.
struct Pixels<'a, 'b> {
    pipeline: &'a Pipeline<'b>,
    known: &'a Known,
    counts: &'a mut Counts,
    machine: Option<Machine>,
    systems: Vec<(usize, usize, u8)>,
    wholes: Vec<Whole>,
    /// For every four pixels: whose they are, and where the first is.
    quads: Vec<(usize, [u32; 2])>,
    /// Which pixels are inside, for each lane, and the weights of the second
    /// and third vertex: with distance, and on the screen. Then depth and w.
    inside: [u32; LANES],
    weights: [[f32; LANES]; 4],
    depth: [f32; LANES],
    far: [f32; LANES],
    /// How the depths of the target are, for the bias.
    grain: Option<f32>,
    range: [f32; 2],
}

/// A vertex on the screen, in 256ths of a pixel, and what is needed of it.
#[derive(Clone, Copy, Default)]
struct Spot {
    x: i64,
    y: i64,
    z: f32,
    /// One divided by w.
    w: f32,
}
const GRID: f32 = 256.0;

impl<'a, 'b> Pixels<'a, 'b> {
    fn new(pipeline: &'a Pipeline<'b>, known: &'a Known, counts: &'a mut Counts) -> Self {
        let machine = pipeline.pixel.as_ref().map(|p| Machine::new(p.shader, LANES, 1));
        let grain = pipeline.depth.and_then(|d| match d.format {
            45 => Some(1.0 / 16_777_216.0),
            55 => Some(1.0 / 65536.0),
            _ => None,
        });
        Self {
            pipeline,
            known,
            counts,
            machine,
            systems: pipeline.pixel.as_ref().map_or(Vec::new(), |p| systems(p.shader)),
            wholes: Vec::new(),
            quads: Vec::new(),
            inside: [0; LANES],
            weights: [[0.0; LANES]; 4],
            depth: [0.0; LANES],
            far: [0.0; LANES],
            grain,
            range: [0.0, 1.0],
        }
    }

    /// A primitive of a stream: to memory, and to the screen.
    fn given(&mut self, stream: u32, vertices: &[&Vertex], number: u32) {
        if let Some(capture) = &self.pipeline.capture {
            let own = || capture.entries.iter().filter(|e| e.0 == stream);
            let used = |slot: usize| own().any(|e| e.4 == slot);
            let fits = |slot: usize| {
                let room = capture.targets[slot].map_or(0, |(memory, at)| memory.len().saturating_sub(at.get()));
                !used(slot) || room >= vertices.len() * capture.strides[slot] as usize
            };
            let counted = &mut self.counts.captured[stream as usize & 3];
            counted[1] += 1;
            // All of it or nothing.
            if (0..4).all(fits) {
                counted[0] += 1;
                for vertex in vertices {
                    let mut inside = [0; 4];
                    for &(_, register, first, count, slot) in own() {
                        let Some((memory, at)) = capture.targets[slot] else { continue };
                        for c in usize::from(first)..usize::from(first + count).min(4) {
                            if let Some(register) = register
                                && let Some(cells) = memory.get(at.get() + inside[slot]..at.get() + inside[slot] + 4)
                            {
                                cells.iter().zip(vertex[register as usize & 31][c].to_le_bytes()).for_each(|(t, b)| t.set(b));
                            }
                            inside[slot] += 4;
                        }
                    }
                    for slot in (0..4).filter(|&s| used(s)) {
                        if let Some((_, at)) = capture.targets[slot] {
                            at.set(at.get() + capture.strides[slot] as usize);
                        }
                    }
                }
            }
        }
        if self.known.drawn == Some(stream) {
            self.primitive(vertices, number);
        }
    }

    fn primitive(&mut self, vertices: &[&Vertex], number: u32) {
        self.counts.clipper_in += 1;
        let known = self.known;
        if known.cull.iter().any(|&(r, c)| vertices.iter().all(|v| v[r][c] < 0.0 || v[r][c].is_nan())) {
            return;
        }
        if vertices.iter().any(|v| v[known.position].iter().any(|p| p.is_nan())) {
            return;
        }
        let mut all: Vec<Vertex> = vertices.iter().map(|v| **v).collect();
        if !self.clip(&mut all) {
            return;
        }
        // Those that are the same everywhere are the first vertex's.
        for &(r, smooth) in known.used.iter().filter(|u| u.0 != known.position) {
            for c in (0..4).filter(|&c| smooth[c] == Smooth::Constant) {
                for n in 0..all.len() {
                    all[n][r][c] = vertices[0][r][c];
                }
            }
        }
        self.counts.clipper_out += 1;
        let first = vertices[0];
        let integer = |at: Option<(usize, usize)>| at.map_or(0, |(r, c)| first[r][c].to_bits());
        let layer = integer(known.layer);
        let which = (integer(known.viewport) as usize).min(self.pipeline.viewports.len().wrapping_sub(1));
        let Some(viewport) = self.pipeline.viewports.get(which).copied() else { return };
        self.range = [viewport.near.min(viewport.far), viewport.near.max(viewport.far)];
        // Nothing outside the viewport, the targets and the scissors.
        let mut within = Rectangle { left: math::floor(viewport.x.max(0.0)) as i32, top: math::floor(viewport.y.max(0.0)) as i32, right: math::ceil(viewport.x + viewport.width) as i32, bottom: math::ceil(viewport.y + viewport.height) as i32 };
        for target in self.pipeline.targets.iter().flatten().chain(&self.pipeline.depth) {
            within.right = within.right.min(target.width as i32);
            within.bottom = within.bottom.min(target.height as i32);
        }
        if self.pipeline.raster.scissor {
            let s = self.pipeline.scissors.get(which).copied().unwrap_or(Rectangle { left: 0, top: 0, right: 0, bottom: 0 });
            within = Rectangle { left: within.left.max(s.left), top: within.top.max(s.top), right: within.right.min(s.right), bottom: within.bottom.min(s.bottom) };
        }
        if within.left >= within.right || within.top >= within.bottom {
            return;
        }
        let spots: Vec<Spot> = all
            .iter()
            .map(|v| {
                let [x, y, z, w] = v[known.position];
                let near = 1.0 / w;
                let on = |v: f32| math::round(v * GRID) as i64;
                Spot {
                    x: on(viewport.x + (x * near + 1.0) * 0.5 * viewport.width),
                    y: on(viewport.y + (1.0 - y * near) * 0.5 * viewport.height),
                    z: viewport.near + z * near * (viewport.far - viewport.near),
                    w: near,
                }
            })
            .collect();
        match all.len() {
            0 => {}
            1 => self.point(&all[0], spots[0], number, layer, within),
            2 => self.line([&all[0], &all[1]], [spots[0], spots[1]], true, number, layer, within, 0.0),
            count => {
                // Which way round, by all of it: a small piece may be a line.
                let area = |a: usize, b: usize, c: usize| (spots[b].x - spots[a].x) * (spots[c].y - spots[a].y) - (spots[b].y - spots[a].y) * (spots[c].x - spots[a].x);
                let total: i64 = (1..count - 1).map(|n| area(0, n, n + 1)).sum();
                if total == 0 {
                    return;
                }
                let raster = self.pipeline.raster;
                let front = (total > 0) != raster.front_counter_clockwise;
                if raster.cull == if front { 2 } else { 3 } {
                    return;
                }
                if raster.wireframe {
                    let bias = self.bias([&spots[0], &spots[1], &spots[2]], area(0, 1, 2));
                    for n in 0..count {
                        let m = (n + 1) % count;
                        self.line([&all[n], &all[m]], [spots[n], spots[m]], front, number, layer, within, bias);
                    }
                    return;
                }
                for n in 1..count - 1 {
                    self.triangle([&all[0], &all[n], &all[n + 1]], [spots[0], spots[n], spots[n + 1]], front, number, layer, within);
                }
            }
        }
    }

    /// Cut off what cannot be seen; is anything left?
    fn clip(&self, all: &mut Vec<Vertex>) -> bool {
        let position = self.known.position;
        // How far the screen's grid goes, beside what is visible.
        const GUARD: f32 = 16.0;
        let planes: [fn([f32; 4]) -> f32; 7] = [
            // Nothing at the eye itself.
            |[_, _, _, w]| w - 1e-6,
            |[_, _, z, _]| z,
            |[_, _, z, w]| w - z,
            |[x, _, _, w]| w * GUARD + x,
            |[x, _, _, w]| w * GUARD - x,
            |[_, y, _, w]| w * GUARD + y,
            |[_, y, _, w]| w * GUARD - y,
        ];
        // What is all on one side of the screen is not cut, but gone.
        let out = |by: fn([f32; 4]) -> bool| all.iter().all(|v| by(v[position]));
        if out(|[x, _, _, w]| x < -w) || out(|[x, _, _, w]| x > w) || out(|[_, y, _, w]| y < -w) || out(|[_, y, _, w]| y > w) {
            return false;
        }
        for (n, plane) in planes.into_iter().enumerate() {
            if (1..=2).contains(&n) && !self.pipeline.raster.depth_clip {
                continue;
            }
            cut(all, |v| plane(v[position]));
        }
        for &(r, c) in &self.known.clip {
            cut(all, |v| if v[r][c].is_nan() { -1.0 } else { v[r][c] });
        }
        !all.is_empty()
    }

    fn bias(&self, [a, b, c]: [&Spot; 3], area: i64) -> f32 {
        let raster = &self.pipeline.raster;
        if raster.bias == 0 && raster.bias_slope == 0.0 {
            return 0.0;
        }
        let grain = self.grain.unwrap_or_else(|| {
            let most = a.z.abs().max(b.z.abs()).max(c.z.abs());
            // The last bit of the largest depth.
            f32::from_bits((most.to_bits() >> 23).saturating_sub(23).max(1) << 23)
        });
        let slope = if area == 0 {
            0.0
        } else {
            let (x1, y1, x2, y2) = ((b.x - a.x) as f32, (b.y - a.y) as f32, (c.x - a.x) as f32, (c.y - a.y) as f32);
            let (z1, z2) = (b.z - a.z, c.z - a.z);
            let by = GRID / area as f32;
            ((z1 * y2 - z2 * y1) * by).abs().max(((z2 * x1 - z1 * x2) * by).abs())
        };
        let bias = raster.bias as f32 * grain + raster.bias_slope * slope;
        if raster.bias_most > 0.0 {
            bias.min(raster.bias_most)
        } else if raster.bias_most < 0.0 {
            bias.max(raster.bias_most)
        } else {
            bias
        }
    }

    fn whole(&mut self, [a, b, c]: [&Vertex; 3], number: u32, front: bool, layer: u32) -> usize {
        let mut values = [*a, *a, *a];
        for &(r, smooth) in &self.known.used {
            for k in 0..4 {
                // What is not a number with a fraction must stay as it is.
                let same = smooth[k] == Smooth::Constant;
                values[1][r][k] = if same { 0.0 } else { b[r][k] - a[r][k] };
                values[2][r][k] = if same { 0.0 } else { c[r][k] - a[r][k] };
            }
        }
        // Once their pixels are done, nobody asks for the others.
        if self.quads.is_empty() {
            self.wholes.clear();
        }
        self.wholes.push(Whole { values, number, front, layer, range: self.range });
        self.wholes.len() - 1
    }

    fn triangle(&mut self, vertices: [&Vertex; 3], mut spots: [Spot; 3], front: bool, number: u32, layer: u32, within: Rectangle) {
        let [a, b, c] = spots;
        let mut area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
        if area == 0 {
            return;
        }
        let bias = self.bias([&a, &b, &c], area);
        let mut vertices = vertices;
        if area < 0 {
            vertices.swap(1, 2);
            spots.swap(1, 2);
            area = -area;
        }
        let [a, b, c] = spots;
        let least = |v: [i64; 3]| (v[0].min(v[1]).min(v[2]) - 128).div_euclid(256);
        let most = |v: [i64; 3]| (v[0].max(v[1]).max(v[2]) + 127).div_euclid(256);
        let (left, right) = (least([a.x, b.x, c.x]).max(within.left.into()), most([a.x, b.x, c.x]).min(i64::from(within.right) - 1));
        let (top, bottom) = (least([a.y, b.y, c.y]).max(within.top.into()), most([a.y, b.y, c.y]).min(i64::from(within.bottom) - 1));
        if left > right || top > bottom {
            return;
        }
        // Each side: how far inside a pixel's middle is, in the area's units. On
        // the line itself it belongs to the triangle that is right of or below it.
        let sides = [(b, c), (c, a), (a, b)].map(|(p, q)| {
            let (dx, dy) = (q.x - p.x, q.y - p.y);
            let begins = dy < 0 || dy == 0 && dx > 0;
            (dx, dy, dx * -p.y + dy * p.x, i64::from(!begins))
        });
        let at = |side: usize, x: i64, y: i64| {
            let (dx, dy, base, _) = sides[side];
            base + dx * (y * 256 + 128) - dy * (x * 256 + 128)
        };
        let own = [sides[0].3, sides[1].3, sides[2].3];
        let by = 1.0 / area as f64;
        let whole = self.whole(vertices, number, front, layer);
        let (dz1, dz2) = (b.z - a.z, c.z - a.z);
        let (left, top) = (left & !1, top & !1);
        let mut y = top;
        while y <= bottom {
            let mut here = [0, 1, 2].map(|s| at(s, left, y));
            let step = sides.map(|s| -s.1 * 256);
            let down = sides.map(|s| s.0 * 256);
            let mut x = left;
            // Where no pixel of these two rows can be: the farthest of the four
            // corners is outside.
            let reach: [i64; 3] = core::array::from_fn(|s| step[s].max(0) + down[s].max(0));
            while x <= right {
                if (0..3).all(|s| here[s] + reach[s] >= own[s]) {
                    let mut inside = [0; 4];
                    let mut some = false;
                    for (lane, inside) in inside.iter_mut().enumerate() {
                        let (px, py) = (x + (lane & 1) as i64, y + (lane >> 1) as i64);
                        let e: [i64; 3] = core::array::from_fn(|s| here[s] + step[s] * (lane & 1) as i64 + down[s] * (lane >> 1) as i64);
                        let is = (0..3).all(|s| e[s] >= own[s]) && px >= within.left.into() && px < within.right.into() && py >= within.top.into() && py < within.bottom.into();
                        *inside = if is { u32::MAX } else { 0 };
                        some |= is;
                    }
                    if some {
                        let first = self.quads.len() * 4;
                        for lane in 0..4 {
                            let e = |s: usize| here[s] + step[s] * (lane & 1) as i64 + down[s] * (lane >> 1) as i64;
                            let (s1, s2) = ((e(1) as f64 * by) as f32, (e(2) as f64 * by) as f32);
                            let near = a.w + (b.w - a.w) * s1 + (c.w - a.w) * s2;
                            let far = 1.0 / near;
                            let to = first + lane;
                            self.weights[0][to] = s1 * b.w * far;
                            self.weights[1][to] = s2 * c.w * far;
                            self.weights[2][to] = s1;
                            self.weights[3][to] = s2;
                            self.depth[to] = a.z + dz1 * s1 + dz2 * s2 + bias;
                            self.far[to] = far;
                        }
                        self.quad(whole, [x as u32, y as u32], inside);
                    }
                }
                x += 2;
                (0..3).for_each(|s| here[s] += step[s] * 2);
            }
            y += 2;
        }
        self.unused(whole);
    }
    /// One that had no pixel is not kept.
    fn unused(&mut self, whole: usize) {
        if whole + 1 == self.wholes.len() && self.quads.last().is_none_or(|q| q.0 != whole) {
            self.wholes.pop();
        }
    }
    fn quad(&mut self, whole: usize, at: [u32; 2], inside: [u32; 4]) {
        let first = self.quads.len() * 4;
        self.inside[first..first + 4].copy_from_slice(&inside);
        self.quads.push((whole, at));
        if self.quads.len() * 4 == LANES {
            self.shade();
        }
    }

    /// One pixel, whose neighbours are only there to be compared with.
    #[allow(clippy::too_many_arguments, reason = "all of a pixel")]
    fn single(&mut self, whole: usize, x: i64, y: i64, within: Rectangle, z: impl Fn(f32) -> f32, w: [f32; 2], along: impl Fn(i64, i64) -> f32) {
        if x < within.left.into() || y < within.top.into() || x >= within.right.into() || y >= within.bottom.into() {
            return;
        }
        let first = self.quads.len() * 4;
        let corner = [x & !1, y & !1];
        let mut inside = [0; 4];
        for (lane, inside) in inside.iter_mut().enumerate() {
            let (px, py) = (corner[0] + (lane & 1) as i64, corner[1] + (lane >> 1) as i64);
            let part = along(px, py);
            let far = 1.0 / (w[0] + (w[1] - w[0]) * part);
            let to = first + lane;
            self.weights[0][to] = part * w[1] * far;
            self.weights[1][to] = 0.0;
            self.weights[2][to] = part;
            self.weights[3][to] = 0.0;
            self.depth[to] = z(part);
            self.far[to] = far;
            *inside = if (px, py) == (x, y) { u32::MAX } else { 0 };
        }
        self.quad(whole, corner.map(|v| v as u32), inside);
    }
    #[allow(clippy::too_many_arguments, reason = "all of a line")]
    fn line(&mut self, vertices: [&Vertex; 2], [a, b]: [Spot; 2], front: bool, number: u32, layer: u32, within: Rectangle, bias: f32) {
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let flat = dx.abs() >= dy.abs();
        let (from, to, side, slope) = if flat { (a.x, b.x, a.y, dy) } else { (a.y, b.y, a.x, dx) };
        let length = to - from;
        if length == 0 {
            return;
        }
        let whole = self.whole([vertices[0], vertices[1], vertices[0]], number, front, layer);
        // The pixels whose middle lies between the ends; not the last one's.
        let (low, high) = if length > 0 { ((from + 127).div_euclid(256), (to + 127).div_euclid(256)) } else { ((to + 128).div_euclid(256), (from + 128).div_euclid(256)) };
        let limits = if flat { (within.left, within.right) } else { (within.top, within.bottom) };
        for n in low.max(limits.0.into())..high.min(limits.1.into()) {
            let across = side + (slope * (n * 256 + 128 - from)).div_euclid(length);
            let other = across.div_euclid(256);
            let (x, y) = if flat { (n, other) } else { (other, n) };
            self.single(whole, x, y, within, |part| a.z + (b.z - a.z) * part + bias, [a.w, b.w], |px, py| {
                let at = if flat { px } else { py };
                ((at * 256 + 128 - from) as f64 / length as f64) as f32
            });
        }
        self.unused(whole);
    }
    fn point(&mut self, vertex: &Vertex, at: Spot, number: u32, layer: u32, within: Rectangle) {
        let whole = self.whole([vertex; 3], number, true, layer);
        // A square of one pixel round it covers the middle of one.
        let on = |v: i64| (v - 1).div_euclid(256);
        self.single(whole, on(at.x), on(at.y), within, |_| at.z, [at.w; 2], |_, _| 0.0);
        self.unused(whole);
    }

    fn flush(&mut self) {
        self.shade();
    }

    /// Shade the pixels there are and bring them to the targets.
    fn shade(&mut self) {
        let count = self.quads.len() * 4;
        self.inside[count..].fill(0);
        if count == 0 {
            return;
        }
        let pipeline = self.pipeline;
        let reads_depth = pipeline.depth.is_some() && (pipeline.depth_stencil.depth || pipeline.depth_stencil.stencil);
        let shader = pipeline.pixel.as_ref().map(|p| p.shader);
        // If the shader cannot change the outcome, what will not be seen need
        // not be shaded.
        let writes_memory = shader.is_some_and(|s| s.unordered.iter().any(|u| *u != crate::shader::Reads::Nothing));
        let early = shader.is_some_and(|s| s.early);
        let mut counted = false;
        if early {
            self.count_samples();
            if reads_depth {
                self.test(None);
            }
            counted = true;
        } else if reads_depth && !pipeline.depth_stencil.stencil && pipeline.depth_stencil.depth && !writes_memory && !shader.is_some_and(|s| s.writes_depth) {
            self.hide();
        }
        if !self.inside[..count].iter().any(|v| *v != 0) {
            self.quads.clear();
            return;
        }
        if let (Some(program), Some(mut machine)) = (&pipeline.pixel, self.machine.take()) {
            self.inputs(&mut machine);
            let mut active = [0; LANES];
            for (quad, on) in self.inside.as_chunks::<4>().0.iter().zip(active.as_chunks_mut::<4>().0) {
                if quad.iter().any(|v| *v != 0) {
                    *on = [u32::MAX; 4];
                }
            }
            self.counts.pixel_runs += self.inside.iter().filter(|v| **v != 0).count() as u64;
            // Pixels that are only there for the others must write nothing.
            machine.run_pixels(program.shader, &program.bound, &active, &self.inside);
            for lane in 0..LANES {
                self.inside[lane] &= !machine.gone[lane];
                if pipeline.to_coverage && f32::from_bits(machine.output[3 * LANES + lane]) < 0.5 || machine.coverage_out[lane] & 1 == 0 {
                    self.inside[lane] = 0;
                }
            }
            if reads_depth && !early {
                let own = program.shader.writes_depth.then_some(&machine.depth[..]);
                self.test(own);
            }
            if !counted {
                self.count_samples();
            }
            if pipeline.sample_mask & 1 == 1 {
                self.blend(&machine);
            }
            self.machine = Some(machine);
        } else {
            if reads_depth {
                self.test(None);
            }
            self.count_samples();
        }
        self.quads.clear();
    }
    fn count_samples(&mut self) {
        self.counts.samples += self.inside.iter().filter(|v| **v != 0).count() as u64;
    }

    fn inputs(&self, machine: &mut Machine) {
        for &(r, smooth) in &self.known.used {
            for c in 0..4 {
                let to = &mut machine.input[(r * 4 + c) * LANES..][..LANES];
                let weights = if smooth[c] == Smooth::Screen { [&self.weights[2], &self.weights[3]] } else { [&self.weights[0], &self.weights[1]] };
                for (n, (whole, _)) in self.quads.iter().enumerate() {
                    let values = &self.wholes[*whole].values;
                    let (base, one, two) = (values[0][r][c], values[1][r][c], values[2][r][c]);
                    for lane in n * 4..n * 4 + 4 {
                        // A whole number may look like none, and is not mixed.
                        to[lane] = if smooth[c] == Smooth::Constant { base } else { base + one * weights[0][lane] + two * weights[1][lane] }.to_bits();
                    }
                }
            }
        }
        for &(r, c, system) in &self.systems {
            for (n, (whole, at)) in self.quads.iter().enumerate() {
                let whole = &self.wholes[*whole];
                for lane in 0..4 {
                    let on = n * 4 + lane;
                    machine.input[(r * 4 + c) * LANES + on] = match (system, c) {
                        (1, 0) => (at[0] as f32 + (lane & 1) as f32 + 0.5).to_bits(),
                        (1, 1) => (at[1] as f32 + (lane >> 1) as f32 + 0.5).to_bits(),
                        (1, 2) => self.depth[on].to_bits(),
                        (1, _) => self.far[on].to_bits(),
                        (4, _) => whole.layer,
                        (7, _) => whole.number,
                        (9, _) => if whole.front { u32::MAX } else { 0 },
                        // The only sample, and what else is given as it came.
                        (10, _) => 0,
                        _ => machine.input[(r * 4 + c) * LANES + on],
                    };
                }
            }
        }
        for (n, (whole, _)) in self.quads.iter().enumerate() {
            machine.primitive[n * 4..n * 4 + 4].fill(self.wholes[*whole].number);
        }
        for lane in 0..LANES {
            machine.coverage[lane] = self.inside[lane] & 1;
            machine.coverage_out[lane] = u32::MAX;
        }
    }

    /// Where a lane's pixel is, and in which layer.
    fn pixel(&self, lane: usize) -> (u32, u32, u32) {
        let (whole, at) = self.quads[lane / 4];
        (at[0] + (lane & 1) as u32, at[1] + (lane >> 1 & 1) as u32, self.wholes[whole].layer)
    }
    fn limited(&self, lane: usize, depth: f32) -> f32 {
        let [near, far] = self.wholes[self.quads[lane / 4].0].range;
        depth.max(near).min(far)
    }
    /// Leave out pixels behind what is there already.
    fn hide(&mut self) {
        let Some(target) = self.pipeline.depth else { return };
        let size = format::size(target.format);
        for lane in 0..self.quads.len() * 4 {
            if self.inside[lane] == 0 {
                continue;
            }
            let (x, y, layer) = self.pixel(lane);
            let mut bytes = [0; 8];
            let Some(cells) = target.place(x, y, layer, size).and_then(|at| target.memory.get(at..at + size)) else { continue };
            bytes.iter_mut().zip(cells).for_each(|(b, c)| *b = c.get());
            let new = format::as_kept(target.format, self.limited(lane, self.depth[lane]));
            if !holds(self.pipeline.depth_stencil.comparison, new, format::read_depth(target.format, &bytes).0) {
                self.inside[lane] = 0;
            }
        }
    }
    /// The tests of depth and stencil, one pixel after the other.
    fn test(&mut self, own: Option<&[u32]>) {
        let pipeline = self.pipeline;
        let Some(target) = pipeline.depth else { return };
        let state = &pipeline.depth_stencil;
        let size = format::size(target.format);
        let has_stencil = format::depth(target.format) == Some(true);
        for lane in 0..self.quads.len() * 4 {
            if self.inside[lane] == 0 {
                continue;
            }
            let (x, y, layer) = self.pixel(lane);
            let Some(cells) = target.place(x, y, layer, size).and_then(|at| target.memory.get(at..at + size)) else {
                self.inside[lane] = 0;
                continue;
            };
            let mut bytes = [0; 8];
            bytes.iter_mut().zip(cells).for_each(|(b, c)| *b = c.get());
            let (old, stencil) = format::read_depth(target.format, &bytes);
            let depth = self.limited(lane, own.map_or(self.depth[lane], |own| f32::from_bits(own[lane])));
            let new = format::as_kept(target.format, depth);
            let face = if self.wholes[self.quads[lane / 4].0].front { &state.front } else { &state.back };
            let stencils = state.stencil && has_stencil;
            let passes = !stencils || holds(face.comparison, (pipeline.stencil & state.read_mask).into(), (stencil & state.read_mask).into());
            let nearer = !state.depth || holds(state.comparison, new, old);
            if stencils && !pipeline.stencil_kept {
                let what = if !passes { face.fail } else if !nearer { face.depth_fail } else { face.pass };
                let value = match what {
                    2 => 0,
                    3 => pipeline.stencil,
                    4 => stencil.saturating_add(1),
                    5 => stencil.saturating_sub(1),
                    6 => !stencil,
                    7 => stencil.wrapping_add(1),
                    8 => stencil.wrapping_sub(1),
                    _ => stencil,
                };
                format::write_depth(target.format, None, Some(value & state.write_mask | stencil & !state.write_mask), &mut bytes);
            }
            let is = passes && nearer;
            if is && state.depth && state.write && !pipeline.depth_kept {
                format::write_depth(target.format, Some(new), None, &mut bytes);
            }
            cells.iter().zip(bytes).for_each(|(c, b)| c.set(b));
            if !is {
                self.inside[lane] = 0;
            }
        }
    }

    fn blend(&mut self, machine: &Machine) {
        let pipeline = self.pipeline;
        let Some(program) = &pipeline.pixel else { return };
        let written: Vec<(usize, u8)> = program.shader.outputs.iter().filter(|e| e.register < 8).map(|e| (e.register as usize, e.mask)).collect();
        for (n, target) in pipeline.targets.iter().enumerate() {
            let Some(target) = target else { continue };
            if !written.iter().any(|w| w.0 == n) {
                continue;
            }
            let state = &pipeline.blends[n];
            let size = format::size(target.format);
            let floats = format::seen(target.format) == Seen::Float;
            let blends = state.on && floats;
            // Formats without a channel, and all four written: nothing of what
            // is there is needed.
            let needs_old = blends || state.mask != 15 || state.logic.is_some();
            for lane in 0..self.quads.len() * 4 {
                if self.inside[lane] == 0 {
                    continue;
                }
                let (x, y, layer) = self.pixel(lane);
                let Some(cells) = target.place(x, y, layer, size).and_then(|at| target.memory.get(at..at + size)) else { continue };
                let source = |register: usize| -> [u32; 4] { core::array::from_fn(|c| machine.output[(register * 4 + c) * LANES + lane]) };
                let mut new = source(n);
                let mut bytes = [0; 16];
                if needs_old {
                    bytes.iter_mut().zip(cells).for_each(|(b, c)| *b = c.get());
                    let old = format::read(target.format, &bytes[..size.max(4)], pipeline.tables);
                    if blends {
                        new = mix(state, new.map(f32::from_bits), source(1).map(f32::from_bits), old.map(f32::from_bits), pipeline.factor, bounded(target.format)).map(f32::to_bits);
                    }
                    if let Some(logic) = state.logic {
                        let before = bytes;
                        format::write(target.format, new, &mut bytes);
                        for (b, d) in bytes.iter_mut().zip(before) {
                            *b = logical(logic, *b, d);
                        }
                        new = format::read(target.format, &bytes[..size.max(4)], pipeline.tables);
                    }
                    for c in (0..4).filter(|c| state.mask >> c & 1 == 0) {
                        new[c] = old[c];
                    }
                }
                format::write(target.format, new, &mut bytes);
                cells.iter().zip(bytes).for_each(|(c, b)| c.set(b));
            }
        }
    }
}

/// Keep the part of a polygon (or of a line or point) where `side` is not
/// below zero.
fn cut(all: &mut Vec<Vertex>, side: impl Fn(&Vertex) -> f32) {
    let sides: Vec<f32> = all.iter().map(&side).collect();
    if sides.iter().all(|s| *s >= 0.0) {
        return;
    }
    let count = all.len();
    let mut out = Vec::with_capacity(count + 1);
    for n in 0..count {
        if sides[n] >= 0.0 {
            out.push(all[n]);
        }
        let m = (n + 1) % count;
        // A line has one side only.
        if count < 3 && m == 0 {
            break;
        }
        if (sides[n] >= 0.0) != (sides[m] >= 0.0) {
            // From the same end whichever way it goes, so that neighbours meet.
            let (from, to) = if sides[n] >= 0.0 { (n, m) } else { (m, n) };
            let part = sides[from] / (sides[from] - sides[to]);
            out.push(core::array::from_fn(|r| {
                core::array::from_fn(|c| {
                    let (a, b) = (all[from][r][c], all[to][r][c]);
                    // Values that are the same, which may be no numbers at all.
                    if a.to_bits() == b.to_bits() { a } else { a + (b - a) * part }
                })
            }));
        }
    }
    *all = out;
}

/// Formats whose numbers go from 0 to 1, or from -1.
fn bounded(format: u32) -> Option<f32> {
    match format {
        2 | 6 | 10 | 16 | 26 | 34 | 41 | 54 => None,
        13 | 31 | 37 | 51 | 58 | 63 => Some(-1.0),
        _ => Some(0.0),
    }
}
fn mix(state: &Blend, mut new: [f32; 4], mut other: [f32; 4], old: [f32; 4], mut by: [f32; 4], bounds: Option<f32>) -> [f32; 4] {
    if let Some(low) = bounds {
        for v in new.iter_mut().chain(&mut other).chain(&mut by) {
            *v = if v.is_nan() { 0.0 } else { v.clamp(low, 1.0) };
        }
    }
    let factor = |which: u32, c: usize| match which {
        1 => 0.0,
        3 => new[c],
        4 => 1.0 - new[c],
        5 => new[3],
        6 => 1.0 - new[3],
        7 => old[3],
        8 => 1.0 - old[3],
        9 => old[c],
        10 => 1.0 - old[c],
        11 => if c == 3 { 1.0 } else { new[3].min(1.0 - old[3]) },
        14 => by[c],
        15 => 1.0 - by[c],
        16 => other[c],
        17 => 1.0 - other[c],
        18 => other[3],
        19 => 1.0 - other[3],
        _ => 1.0,
    };
    core::array::from_fn(|c| {
        let [source, destination, operation] = if c == 3 { state.alpha } else { state.colour };
        let (a, b) = (new[c] * factor(source, c), old[c] * factor(destination, c));
        match operation {
            2 => a - b,
            3 => b - a,
            4 => new[c].min(old[c]),
            5 => new[c].max(old[c]),
            _ => a + b,
        }
    })
}
/// `D3D11_LOGIC_OP`.
fn logical(which: u32, s: u8, d: u8) -> u8 {
    match which {
        0 => 0,
        1 => 255,
        2 => s,
        3 => !s,
        4 => d,
        5 => !d,
        6 => s & d,
        7 => !(s & d),
        8 => s | d,
        9 => !(s | d),
        10 => s ^ d,
        11 => !(s ^ d),
        12 => s & !d,
        13 => !s & d,
        14 => s | !d,
        _ => !s | d,
    }
}

/// Run a compute shader for so many groups.
pub fn dispatch(program: &Program, groups: [u32; 3]) {
    let shader = program.shader;
    if shader.stage != Stage::Compute {
        return;
    }
    let [x, y, z] = shader.group;
    let lanes = (x * y * z) as usize;
    let mut machine = Machine::new(shader, lanes, 1);
    let active = vec![u32::MAX; lanes];
    for lane in 0..lanes as u32 {
        for (c, v) in [lane % x, lane / x % y, lane / x / y].into_iter().enumerate() {
            machine.thread_in_group[c * lanes + lane as usize] = v;
        }
    }
    for gz in 0..groups[2] {
        for gy in 0..groups[1] {
            for gx in 0..groups[0] {
                machine.group = [gx, gy, gz];
                machine.new_group();
                for (c, (group, size)) in [(gx, x), (gy, y), (gz, z)].into_iter().enumerate() {
                    for lane in 0..lanes {
                        machine.thread[c * lanes + lane] = group * size + machine.thread_in_group[c * lanes + lane];
                    }
                }
                machine.run(shader, &program.bound, &active);
            }
        }
    }
}
