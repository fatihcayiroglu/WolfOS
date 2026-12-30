//! ID3D11DeviceContext: what is set, and what is drawn with it. Everything is
//! done when it is asked for; nothing waits.

use alloc::vec::Vec;
use core::cell::{Cell, RefCell};

use super::device::{self, State, View, ViewOf, answer, bind, table};
use super::object::*;
use crate::{Unread, Word};
use crate::raw::{get, maybe, put};
use crate::time;
use wolfos_wolfdx::draw::{self, Blend, Capture, Counts, DepthStencil, Draw, Pipeline, Program, Raster, Rectangle, Stream, Viewport};
use wolfos_wolfdx::format::{self, Seen, Tables};
use wolfos_wolfdx::resource::{self, Part};
use wolfos_wolfdx::run::{Bound, View as Seeing};
use wolfos_wolfdx::shader::Stage;
use wolfos_wolfdx::texture::{Dimension, Memory, Sampler};

type Slot = Option<Held>;

const VERTEX: usize = 0;
const HULL: usize = 1;
const DOMAIN: usize = 2;
const GEOMETRY: usize = 3;
const PIXEL: usize = 4;
const COMPUTE: usize = 5;

/// What one stage of the pipeline has.
struct Own {
    shader: Slot,
    /// Memory, and which of its registers: from where on, and how many.
    constants: [(Slot, u32, u32); 14],
    resources: Vec<Slot>,
    samplers: [Slot; 16],
}
struct Set {
    stages: [Own; 6],
    layout: Slot,
    vertices: Vec<(Slot, u32, u32)>,
    indices: (Slot, u32, u32),
    topology: u32,
    targets: [Slot; 8],
    depth: Slot,
    /// By the pixel shader's names, and by the compute shader's.
    unordered: [[Slot; 8]; 2],
    blend: Slot,
    factor: [f32; 4],
    samples: u32,
    depth_stencil: Slot,
    stencil: u32,
    raster: Slot,
    viewports: Vec<Viewport>,
    scissors: Vec<Rectangle>,
    captures: [Slot; 4],
    predicate: (Slot, bool),
}
impl Default for Set {
    fn default() -> Self {
        let own = || Own { shader: None, constants: [const { (None, 0, 4096) }; 14], resources: (0..128).map(|_| None).collect(), samplers: [const { None }; 16] };
        Self {
            stages: core::array::from_fn(|_| own()),
            layout: None,
            vertices: (0..32).map(|_| (None, 0, 0)).collect(),
            indices: (None, 0, 0),
            topology: 0,
            targets: [const { None }; 8],
            depth: None,
            unordered: [const { [const { None }; 8] }; 2],
            blend: None,
            factor: [1.0; 4],
            samples: u32::MAX,
            depth_stencil: None,
            stencil: 0,
            raster: None,
            viewports: Vec::new(),
            scissors: Vec::new(),
            captures: [const { None }; 4],
            predicate: (None, false),
        }
    }
}
pub struct Context {
    set: RefCell<Set>,
    counts: Cell<Counts>,
}
impl Context {
    pub fn new() -> Self {
        Self { set: RefCell::default(), counts: Cell::default() }
    }
}

fn set(this: Word) -> core::cell::RefMut<'static, Set> {
    of(this).context().set.borrow_mut()
}
fn tables(this: Word) -> &'static Tables {
    match of(this).parent() {
        Some(device) => &device.device().tables,
        None => panic!("a context of no device"),
    }
}
/// The slots from `start` on, with what the program has for each.
fn slots(start: u32, count: u32, most: usize) -> impl Iterator<Item = (usize, usize)> {
    (0..count as usize).map(move |n| (start as usize + n, n)).filter(move |s| s.0 < most)
}
fn held(list: *const Word, n: usize) -> Slot {
    if list.is_null() { None } else { maybe_of(get(list.wrapping_add(n))).map(Held::new) }
}
fn give(slot: &Slot) -> Word {
    slot.as_ref().map_or(0, |o| o.given())
}

// What each stage has.

extern "win64" fn set_constants<const S: usize>(this: Word, start: u32, count: u32, list: *const Word) {
    let mut set = set(this);
    for (slot, n) in slots(start, count, 14) {
        set.stages[S].constants[slot] = (held(list, n), 0, 4096);
    }
}
extern "win64" fn set_constants_1<const S: usize>(this: Word, start: u32, count: u32, list: *const Word, first: *const u32, many: *const u32) {
    let mut set = set(this);
    for (slot, n) in slots(start, count, 14) {
        let or = |from: *const u32, other: u32| if from.is_null() { other } else { get(from.wrapping_add(n)) };
        set.stages[S].constants[slot] = (held(list, n), or(first, 0), or(many, 4096));
    }
}
extern "win64" fn get_constants<const S: usize>(this: Word, start: u32, count: u32, list: *mut Word) {
    get_constants_1::<S>(this, start, count, list, core::ptr::null_mut(), core::ptr::null_mut());
}
extern "win64" fn get_constants_1<const S: usize>(this: Word, start: u32, count: u32, list: *mut Word, first: *mut u32, many: *mut u32) {
    let set = set(this);
    for (slot, n) in slots(start, count, 14) {
        let (buffer, from, count) = &set.stages[S].constants[slot];
        for (to, value) in [(first, *from), (many, *count)] {
            if !to.is_null() {
                put(to.wrapping_add(n), value);
            }
        }
        if !list.is_null() {
            put(list.wrapping_add(n), give(buffer));
        }
    }
}
extern "win64" fn set_resources<const S: usize>(this: Word, start: u32, count: u32, list: *const Word) {
    let mut set = set(this);
    for (slot, n) in slots(start, count, 128) {
        // What is drawn in cannot be read at the same time.
        let new = held(list, n).filter(|new| new.view().is_some_and(|new| !set.is_written(new, S == COMPUTE)));
        set.stages[S].resources[slot] = new;
    }
}
extern "win64" fn get_resources<const S: usize>(this: Word, start: u32, count: u32, list: *mut Word) {
    let set = set(this);
    slots(start, count, 128).for_each(|(slot, n)| put(list.wrapping_add(n), give(&set.stages[S].resources[slot])));
}
extern "win64" fn set_samplers<const S: usize>(this: Word, start: u32, count: u32, list: *const Word) {
    let mut set = set(this);
    slots(start, count, 16).for_each(|(slot, n)| set.stages[S].samplers[slot] = held(list, n));
}
extern "win64" fn get_samplers<const S: usize>(this: Word, start: u32, count: u32, list: *mut Word) {
    let set = set(this);
    slots(start, count, 16).for_each(|(slot, n)| put(list.wrapping_add(n), give(&set.stages[S].samplers[slot])));
}
extern "win64" fn set_shader<const S: usize>(this: Word, shader: Word, _instances: *const Word, _count: u32) {
    set(this).stages[S].shader = maybe_of(shader).map(Held::new);
}
extern "win64" fn get_shader<const S: usize>(this: Word, to: *mut Word, _instances: *mut Word, count: *mut u32) {
    put(to, give(&set(this).stages[S].shader));
    maybe(count, 0);
}

impl Set {
    fn is_written(&self, new: &View, by_compute: bool) -> bool {
        let meets = |slot: &Slot| slot.as_ref().and_then(|s| s.view()).is_some_and(|v| v.meets(new));
        if by_compute {
            return self.unordered[1].iter().any(meets);
        }
        let depth = self.depth.as_ref().and_then(|d| d.view()).is_some_and(|d| {
            // Unless it is said that its depth, or its stencil, stays.
            let kept = if format::seen(new.format) == Seen::Uint { 2 } else { 1 };
            d.meets(new) && d.flags & kept == 0
        });
        depth || self.targets.iter().chain(&self.unordered[0]).any(meets)
    }
    /// What is written from now on is no longer read.
    fn stop_reading(&mut self, by_compute: bool) {
        for s in 0..6 {
            if (s == COMPUTE) != by_compute {
                continue;
            }
            for slot in 0..128 {
                let gone = self.stages[s].resources[slot].as_ref().and_then(|r| r.view()).is_some_and(|v| self.is_written(v, by_compute));
                if gone {
                    self.stages[s].resources[slot] = None;
                }
            }
        }
    }
}

// Vertices.

extern "win64" fn set_layout(this: Word, layout: Word) {
    set(this).layout = maybe_of(layout).map(Held::new);
}
extern "win64" fn get_layout(this: Word, to: *mut Word) {
    put(to, give(&set(this).layout));
}
extern "win64" fn set_vertices(this: Word, start: u32, count: u32, list: *const Word, strides: *const u32, offsets: *const u32) {
    let mut set = set(this);
    for (slot, n) in slots(start, count, 32) {
        let number = |from: *const u32| if from.is_null() { 0 } else { get(from.wrapping_add(n)) };
        set.vertices[slot] = (held(list, n), number(strides), number(offsets));
    }
}
extern "win64" fn get_vertices(this: Word, start: u32, count: u32, list: *mut Word, strides: *mut u32, offsets: *mut u32) {
    let set = set(this);
    for (slot, n) in slots(start, count, 32) {
        let (buffer, stride, offset) = &set.vertices[slot];
        if !list.is_null() {
            put(list.wrapping_add(n), give(buffer));
        }
        for (to, value) in [(strides, stride), (offsets, offset)] {
            if !to.is_null() {
                put(to.wrapping_add(n), *value);
            }
        }
    }
}
extern "win64" fn set_indices(this: Word, buffer: Word, format: u32, offset: u32) {
    set(this).indices = (maybe_of(buffer).map(Held::new), format, offset);
}
extern "win64" fn get_indices(this: Word, buffer: *mut Word, format: *mut u32, offset: *mut u32) {
    let set = set(this);
    if !buffer.is_null() {
        put(buffer, give(&set.indices.0));
    }
    maybe(format, set.indices.1);
    maybe(offset, set.indices.2);
}
extern "win64" fn set_topology(this: Word, topology: u32) {
    set(this).topology = topology;
}
extern "win64" fn get_topology(this: Word, to: *mut u32) {
    put(to, set(this).topology);
}
extern "win64" fn set_captures(this: Word, count: u32, list: *const Word, offsets: *const u32) {
    let mut set = set(this);
    for n in 0..4 {
        let new = if n < count as usize { held(list, n) } else { None };
        // All ones: go on where it ended.
        if let Some(r) = new.as_ref().and_then(|b| b.resource())
            && !offsets.is_null()
            && get(offsets.wrapping_add(n)) != u32::MAX
        {
            r.filled.set(get(offsets.wrapping_add(n)) as usize);
        }
        set.captures[n] = new;
    }
}
extern "win64" fn get_captures(this: Word, count: u32, list: *mut Word) {
    let set = set(this);
    slots(0, count, 4).for_each(|(slot, n)| put(list.wrapping_add(n), give(&set.captures[slot])));
}

// Where it is drawn, and how.

fn put_targets(set: &mut Set, count: u32, list: *const Word, depth: Word) {
    for n in 0..8 {
        set.targets[n] = if n < count as usize { held(list, n) } else { None };
    }
    set.depth = maybe_of(depth).map(Held::new);
}
extern "win64" fn set_targets(this: Word, count: u32, list: *const Word, depth: Word) {
    let mut set = set(this);
    put_targets(&mut set, count, list, depth);
    set.unordered[0] = Default::default();
    set.stop_reading(false);
}
/// The first numbers of buffers that shaders count in.
fn start_counters(view: &Slot, list: *const u32, n: usize) {
    if let Some(counter) = view.as_ref().and_then(|v| v.view()).and_then(|v| v.counter())
        && !list.is_null()
        && get(list.wrapping_add(n)) != u32::MAX
    {
        counter.set(get(list.wrapping_add(n)));
    }
}
#[allow(clippy::too_many_arguments)]
extern "win64" fn set_targets_and_unordered(this: Word, count: u32, list: *const Word, depth: Word, start: u32, unordered: u32, views: *const Word, counters: *const u32) {
    let mut set = set(this);
    // All ones: what is there stays.
    if count != u32::MAX {
        put_targets(&mut set, count, list, depth);
    }
    if unordered != u32::MAX {
        set.unordered[0] = Default::default();
        for (slot, n) in slots(start, unordered, 8) {
            let view = held(views, n);
            start_counters(&view, counters, n);
            set.unordered[0][slot] = view;
        }
    }
    set.stop_reading(false);
}
extern "win64" fn set_compute_unordered(this: Word, start: u32, count: u32, views: *const Word, counters: *const u32) {
    let mut set = set(this);
    for (slot, n) in slots(start, count, 8) {
        let view = held(views, n);
        start_counters(&view, counters, n);
        set.unordered[1][slot] = view;
    }
    set.stop_reading(true);
}
extern "win64" fn get_compute_unordered(this: Word, start: u32, count: u32, to: *mut Word) {
    let set = set(this);
    slots(start, count, 8).for_each(|(slot, n)| put(to.wrapping_add(n), give(&set.unordered[1][slot])));
}
extern "win64" fn get_targets(this: Word, count: u32, list: *mut Word, depth: *mut Word) {
    let set = set(this);
    if !list.is_null() {
        slots(0, count, 8).for_each(|(slot, n)| put(list.wrapping_add(n), give(&set.targets[slot])));
    }
    if !depth.is_null() {
        put(depth, give(&set.depth));
    }
}
extern "win64" fn get_targets_and_unordered(this: Word, count: u32, list: *mut Word, depth: *mut Word, start: u32, unordered: u32, views: *mut Word) {
    get_targets(this, count, list, depth);
    if !views.is_null() {
        let set = set(this);
        slots(start, unordered, 8).for_each(|(slot, n)| put(views.wrapping_add(n), give(&set.unordered[0][slot])));
    }
}
extern "win64" fn set_blend(this: Word, state: Word, factor: *const [f32; 4], samples: u32) {
    let mut set = set(this);
    set.blend = maybe_of(state).map(Held::new);
    set.factor = if factor.is_null() { [1.0; 4] } else { get(factor) };
    set.samples = samples;
}
extern "win64" fn get_blend(this: Word, state: *mut Word, factor: *mut [f32; 4], samples: *mut u32) {
    let set = set(this);
    if !state.is_null() {
        put(state, give(&set.blend));
    }
    maybe(factor, set.factor);
    maybe(samples, set.samples);
}
extern "win64" fn set_depth_stencil(this: Word, state: Word, stencil: u32) {
    let mut set = set(this);
    set.depth_stencil = maybe_of(state).map(Held::new);
    set.stencil = stencil;
}
extern "win64" fn get_depth_stencil(this: Word, state: *mut Word, stencil: *mut u32) {
    let set = set(this);
    if !state.is_null() {
        put(state, give(&set.depth_stencil));
    }
    maybe(stencil, set.stencil);
}
extern "win64" fn set_raster(this: Word, state: Word) {
    set(this).raster = maybe_of(state).map(Held::new);
}
extern "win64" fn get_raster(this: Word, to: *mut Word) {
    put(to, give(&set(this).raster));
}
extern "win64" fn set_viewports(this: Word, count: u32, from: *const [f32; 6]) {
    set(this).viewports = (0..count.min(16) as usize)
        .map(|n| {
            let [x, y, width, height, near, far] = get(from.wrapping_add(n));
            Viewport { x, y, width, height, near, far }
        })
        .collect();
}
extern "win64" fn get_viewports(this: Word, count: *mut u32, to: *mut [f32; 6]) {
    let set = set(this);
    if !to.is_null() {
        for n in 0..get(count) as usize {
            put(to.wrapping_add(n), set.viewports.get(n).map_or([0.0; 6], |v| [v.x, v.y, v.width, v.height, v.near, v.far]));
        }
    }
    put(count, set.viewports.len() as u32);
}
fn rectangle([left, top, right, bottom]: [i32; 4]) -> Rectangle {
    Rectangle { left, top, right, bottom }
}
extern "win64" fn set_scissors(this: Word, count: u32, from: *const [i32; 4]) {
    set(this).scissors = (0..count.min(16) as usize).map(|n| rectangle(get(from.wrapping_add(n)))).collect();
}
extern "win64" fn get_scissors(this: Word, count: *mut u32, to: *mut [i32; 4]) {
    let set = set(this);
    if !to.is_null() {
        for n in 0..get(count) as usize {
            put(to.wrapping_add(n), set.scissors.get(n).map_or([0; 4], |r| [r.left, r.top, r.right, r.bottom]));
        }
    }
    put(count, set.scissors.len() as u32);
}
extern "win64" fn set_predicate(this: Word, predicate: Word, value: u32) {
    set(this).predicate = (maybe_of(predicate).map(Held::new), value != 0);
}
extern "win64" fn get_predicate(this: Word, predicate: *mut Word, value: *mut u32) {
    let set = set(this);
    if !predicate.is_null() {
        put(predicate, give(&set.predicate.0));
    }
    maybe(value, set.predicate.1.into());
}
extern "win64" fn clear_state(this: Word) {
    let old = core::mem::take(&mut *set(this));
    drop(old);
}

// Drawing.

fn seen(slot: &Slot) -> Seeing<'_> {
    slot.as_ref().and_then(|s| s.view()).map_or(Seeing::Nothing, View::seeing)
}
impl Own {
    fn program<'a>(&'a self, tables: &'a Tables, unordered: &'a [Seeing<'a>]) -> Option<Program<'a>> {
        let shader = self.shader.as_ref()?.shader()?;
        let constants = self.constants.iter().map(|(buffer, first, count)| {
            let memory = memory(buffer).unwrap_or_default();
            let first = (*first as usize * 16).min(memory.len());
            &memory[first..memory.len().min(first + *count as usize * 16)]
        });
        let samplers = self.samplers.iter().map(|s| match s.as_ref().map(|s| &s.kind) {
            Some(Kind::State(State::Sampler(sampler, _))) => *sampler,
            _ => Sampler::default(),
        });
        // No more than the shader names.
        let resources = self.resources.iter().take(shader.resources.len()).map(seen);
        Some(Program { shader, bound: Bound { tables, constants: constants.collect(), samplers: samplers.collect(), resources: resources.collect(), unordered } })
    }
}
impl Set {
    fn skips(&self) -> bool {
        self.predicate.0.as_ref().and_then(|p| p.query()).is_some_and(|q| q.holds() == self.predicate.1)
    }
    fn draw(&self, tables: &Tables, call: Draw, indexed: bool, counts: &mut Counts) {
        if self.skips() {
            return;
        }
        let nothing = [];
        let unordered: Vec<Seeing> = self.unordered[0].iter().map(seen).collect();
        let Some(vertex) = self.stages[VERTEX].program(tables, &nothing) else { return };
        // Patches need stages that no device of this level has.
        if self.stages[HULL].shader.is_some() || self.stages[DOMAIN].shader.is_some() {
            return;
        }
        let last = self.stages[GEOMETRY].shader.as_ref().map(|s| &s.kind);
        let capture = if let Some(Kind::Shader(_, Some(c))) = last {
            Some(Capture {
                entries: c.entries.clone(),
                strides: c.strides,
                targets: core::array::from_fn(|n| self.captures[n].as_ref().and_then(|b| b.resource()).filter(|r| r.bind & bind::CAPTURE != 0).map(|r| (r.memory(), &r.filled))),
                drawn: c.drawn,
            })
        } else {
            None
        };
        // One made of a vertex shader only passes on.
        let geometry = self.stages[GEOMETRY].program(tables, &nothing).filter(|p| p.shader.stage == Stage::Geometry);
        let pixel = self.stages[PIXEL].program(tables, &unordered);
        let streams = self.vertices.iter().map(|(b, stride, offset)| Stream { memory: memory(b).unwrap_or_default(), stride: *stride, offset: *offset });
        let indices = if indexed {
            let size = match self.indices.1 {
                57 => 2,
                42 => 4,
                _ => return,
            };
            let Some(memory) = memory(&self.indices.0) else { return };
            Some((memory.get(self.indices.2 as usize..).unwrap_or_default(), size))
        } else {
            None
        };
        let raster = if let Some(State::Raster(r, _)) = state(&self.raster) { *r } else { Raster::default() };
        let depth_stencil = if let Some(State::DepthStencil(d, _)) = state(&self.depth_stencil) { *d } else { DepthStencil::default() };
        let (blends, to_coverage) = if let Some(State::Blend(b)) = state(&self.blend) { (b.targets, b.to_coverage) } else { ([Blend::default(); 8], false) };
        let depth = self.depth.as_ref().and_then(|d| d.view());
        let pipeline = Pipeline {
            tables,
            vertex,
            geometry,
            pixel,
            capture,
            attributes: if let Some(Kind::InputLayout(layout)) = self.layout.as_ref().map(|l| &l.kind) { layout.attributes.clone() } else { Vec::new() },
            streams: streams.collect(),
            indices,
            topology: self.topology,
            raster,
            viewports: self.viewports.clone(),
            scissors: self.scissors.clone(),
            depth_stencil,
            stencil: self.stencil as u8,
            blends,
            factor: self.factor,
            to_coverage,
            sample_mask: self.samples,
            targets: self.targets.iter().map(|t| t.as_ref().and_then(|t| t.view()).and_then(View::target)).collect(),
            depth: depth.and_then(View::target),
            depth_kept: depth.is_some_and(|d| d.flags & 1 != 0),
            stencil_kept: depth.is_some_and(|d| d.flags & 2 != 0),
        };
        draw::draw(&pipeline, call, counts);
    }
}
fn memory(slot: &Slot) -> Option<Memory<'_>> {
    slot.as_ref()?.resource().map(|r| r.memory())
}
fn state(slot: &Slot) -> Option<&State> {
    if let Kind::State(state) = &slot.as_ref()?.kind { Some(state) } else { None }
}
fn draw_as(this: Word, call: Draw, indexed: bool) {
    let context = of(this).context();
    let mut counts = context.counts.get();
    context.set.borrow().draw(tables(this), call, indexed, &mut counts);
    context.counts.set(counts);
}
extern "win64" fn draw(this: Word, count: u32, first: u32) {
    draw_as(this, Draw { count, first, instances: 1, ..Draw::default() }, false);
}
extern "win64" fn draw_indexed(this: Word, count: u32, first: u32, base: i32) {
    draw_as(this, Draw { count, first, base, instances: 1, first_instance: 0 }, true);
}
extern "win64" fn draw_instanced(this: Word, count: u32, instances: u32, first: u32, first_instance: u32) {
    draw_as(this, Draw { count, first, base: 0, instances, first_instance }, false);
}
extern "win64" fn draw_indexed_instanced(this: Word, count: u32, instances: u32, first: u32, base: i32, first_instance: u32) {
    draw_as(this, Draw { count, first, base, instances, first_instance }, true);
}
extern "win64" fn draw_captured(this: Word) {
    let count = {
        let set = set(this);
        let (buffer, stride, offset) = &set.vertices[0];
        buffer.as_ref().and_then(|b| b.resource()).map_or(0, |r| (r.filled.get().saturating_sub(*offset as usize)) as u32 / (*stride).max(1))
    };
    draw(this, count, 0);
}
/// Numbers from a buffer, as a shader may have written them.
fn numbers<const N: usize>(buffer: Word, at: u32) -> Option<[u32; N]> {
    let memory = maybe_of(buffer)?.resource()?.memory();
    let cells = memory.get(at as usize..(at as usize).checked_add(N * 4)?)?;
    Some(core::array::from_fn(|n| u32::from_le_bytes(core::array::from_fn(|b| cells[n * 4 + b].get()))))
}
extern "win64" fn draw_indexed_by(this: Word, buffer: Word, at: u32) {
    if let Some([count, instances, first, base, first_instance]) = numbers(buffer, at) {
        draw_indexed_instanced(this, count, instances, first, base as i32, first_instance);
    }
}
extern "win64" fn draw_by(this: Word, buffer: Word, at: u32) {
    if let Some([count, instances, first, first_instance]) = numbers(buffer, at) {
        draw_instanced(this, count, instances, first, first_instance);
    }
}
extern "win64" fn dispatch(this: Word, x: u32, y: u32, z: u32) {
    let context = of(this).context();
    let set = context.set.borrow();
    let most = 65535;
    if set.skips() || x.max(y).max(z) > most {
        return;
    }
    let unordered: Vec<Seeing> = set.unordered[1].iter().map(seen).collect();
    if let Some(program) = set.stages[COMPUTE].program(tables(this), &unordered) {
        draw::dispatch(&program, [x, y, z]);
        let mut counts = context.counts.get();
        counts.compute_runs += u64::from(x) * u64::from(y) * u64::from(z) * program.shader.group.iter().map(|g| u64::from(*g)).product::<u64>();
        context.counts.set(counts);
    }
}
extern "win64" fn dispatch_by(this: Word, buffer: Word, at: u32) {
    if let Some([x, y, z]) = numbers(buffer, at) {
        dispatch(this, x, y, z);
    }
}

// Memory.

/// D3D11_MAPPED_SUBRESOURCE
#[repr(C)]
#[derive(Clone, Copy)]
struct Mapped {
    at: Word,
    row: u32,
    slice: u32,
}
extern "win64" fn map(_this: Word, resource: Word, number: u32, how: u32, _flags: u32, to: *mut Mapped) -> u32 {
    maybe(to, Mapped { at: 0, row: 0, slice: 0 });
    let Some(r) = maybe_of(resource).and_then(|r| r.resource()) else { return INVALID };
    const WRITE: u32 = 0x1_0000;
    const READ: u32 = 0x2_0000;
    // READ, WRITE, both, WRITE_DISCARD, WRITE_NO_OVERWRITE
    let fine = match how {
        1 => r.cpu & READ != 0,
        2 => r.cpu & WRITE != 0 && r.usage == 3,
        3 => r.cpu == READ | WRITE && r.usage == 3,
        4 => r.cpu & WRITE != 0 && r.usage == 2,
        5 => r.cpu & WRITE != 0 && r.usage == 2 && r.bind & !(bind::VERTICES | bind::INDICES | bind::CONSTANTS | bind::RESOURCE) == 0,
        _ => false,
    };
    if !fine {
        return INVALID;
    }
    let memory = r.memory();
    let (at, row, slice) = if r.shape == device::Shape::Buffer {
        if number != 0 {
            return INVALID;
        }
        (0, memory.len(), memory.len())
    } else {
        let Some((level, _)) = r.layout.sub(number) else { return INVALID };
        (level.at, level.row, level.slice)
    };
    maybe(to, Mapped { at: memory[at..].as_ptr() as Word, row: row as u32, slice: slice as u32 });
    OK
}
/// What the program wrote is where it belongs already.
extern "win64" fn unmap(_this: Word, _resource: Word, _number: u32) {}

fn part(from: *const [u32; 6]) -> Option<Part> {
    (!from.is_null()).then(|| {
        let [left, top, front, right, bottom, back] = get(from);
        Part { from: [left, top, front], to: [right, bottom, back] }
    })
}
extern "win64" fn update(_this: Word, to: Word, number: u32, place: *const [u32; 6], from: *const u8, row: u32, slice: u32) {
    if let Some(r) = maybe_of(to).and_then(|r| r.resource()).filter(|r| r.usage == 0) {
        device::write(r, number, part(place), from, row as usize, slice as usize);
    }
}
extern "win64" fn update_1(this: Word, to: Word, number: u32, place: *const [u32; 6], from: *const u8, row: u32, slice: u32, _flags: u32) {
    update(this, to, number, place, from, row, slice);
}
extern "win64" fn copy_resource(_this: Word, to: Word, from: Word) {
    let (Some(to), Some(from)) = (maybe_of(to).and_then(|r| r.resource()), maybe_of(from).and_then(|r| r.resource())) else { return };
    let same = to.shape == from.shape && to.sides == from.sides && to.layout.levels == from.layout.levels && to.layout.layers == from.layout.layers;
    if same && to.usage != 1 {
        resource::copy_bytes(to.memory(), 0, from.memory(), 0, from.memory().len());
    }
}
#[allow(clippy::too_many_arguments)]
extern "win64" fn copy_part(_this: Word, to: Word, number: u32, x: u32, y: u32, z: u32, from: Word, source: u32, place: *const [u32; 6]) {
    let (Some(to), Some(from)) = (maybe_of(to).and_then(|r| r.resource()), maybe_of(from).and_then(|r| r.resource())) else { return };
    if to.usage == 1 {
        return;
    }
    let part = part(place);
    let buffer = device::Shape::Buffer;
    if to.shape == buffer && from.shape == buffer {
        let (first, end) = part.map_or((0, from.memory().len()), |p| (p.from[0] as usize, p.to[0] as usize));
        resource::copy_bytes(to.memory(), x as usize, from.memory(), first, end.saturating_sub(first));
    } else if to.shape != buffer && from.shape != buffer {
        resource::copy((to.memory(), &to.layout, number), [x, y, z], (from.memory(), &from.layout, source), part);
    }
}
#[allow(clippy::too_many_arguments)]
extern "win64" fn copy_part_1(this: Word, to: Word, number: u32, x: u32, y: u32, z: u32, from: Word, source: u32, place: *const [u32; 6], _flags: u32) {
    copy_part(this, to, number, x, y, z, from, source, place);
}
/// One sample for each pixel is all there is: they are only copied.
extern "win64" fn resolve(this: Word, to: Word, number: u32, from: Word, source: u32, _format: u32) {
    copy_part(this, to, number, 0, 0, 0, from, source, core::ptr::null());
}
extern "win64" fn copy_count(_this: Word, to: Word, at: u32, view: Word) {
    let (Some(to), Some(view)) = (maybe_of(to).and_then(|r| r.resource()), maybe_of(view).and_then(|v| v.view())) else { return };
    if let (Some(counter), Some(cells)) = (view.counter(), to.memory().get(at as usize..(at as usize).saturating_add(4))) {
        cells.iter().zip(counter.get().to_le_bytes()).for_each(|(c, b)| c.set(b));
    }
}

/// A colour as the format has its numbers.
fn colour_for(format: u32, colour: [f32; 4]) -> [u32; 4] {
    match format::seen(format) {
        Seen::Uint => colour.map(|c| c as u32),
        Seen::Sint => colour.map(|c| c as i32 as u32),
        _ => colour.map(f32::to_bits),
    }
}
fn clear(view: &View, format: u32, value: [u32; 4], places: Option<&[Rectangle]>) {
    let Some(r) = view.resource.resource() else { return };
    if view.dimension == Dimension::Buffer {
        let (first, end, size) = view.span();
        let mut texel = [0; 16];
        format::write(format, value, &mut texel);
        r.memory().get(first..end).unwrap_or_default().chunks_exact(size).for_each(|cells| cells.iter().zip(texel).for_each(|(c, b)| c.set(b)));
        return;
    }
    for (number, part) in view.parts() {
        let Some(places) = places else {
            resource::clear(r.memory(), &r.layout, number, format, value, part);
            continue;
        };
        let Some((level, _)) = r.layout.sub(number) else { continue };
        for place in places {
            let whole = part.unwrap_or(r.layout.whole(&level));
            let near = |v: i32, most: u32| (v.max(0) as u32).min(most);
            let part = Part {
                from: [near(place.left, whole.to[0]), near(place.top, whole.to[1]), whole.from[2]],
                to: [near(place.right, whole.to[0]), near(place.bottom, whole.to[1]), whole.to[2]],
            };
            resource::clear(r.memory(), &r.layout, number, format, value, Some(part));
        }
    }
}
extern "win64" fn clear_target(_this: Word, view: Word, colour: *const [f32; 4]) {
    if let Some(view) = maybe_of(view).and_then(|v| v.view()).filter(|v| v.of == ViewOf::Target) {
        clear(view, view.format, colour_for(view.format, get(colour)), None);
    }
}
extern "win64" fn clear_unordered_floats(_this: Word, view: Word, colour: *const [f32; 4]) {
    if let Some(view) = maybe_of(view).and_then(|v| v.view()).filter(|v| v.of == ViewOf::Unordered && v.format != 0) {
        clear(view, view.format, colour_for(view.format, get(colour)), None);
    }
}
/// The bits as they are, in the format's family with whole numbers.
extern "win64" fn clear_unordered_words(_this: Word, view: Word, words: *const [u32; 4]) {
    let Some(view) = maybe_of(view).and_then(|v| v.view()).filter(|v| v.of == ViewOf::Unordered) else { return };
    let value = get(words);
    if let Seeing::Buffer(buffer) = view.seeing() {
        // Records are filled with the first one.
        (0..buffer.memory.len() / 4).for_each(|n| buffer.put(n * 4, value[0]));
        return;
    }
    let format = match format::family(view.format) {
        1 => 3,
        5 => 7,
        9 => 12,
        15 => 17,
        23 => 25,
        27 => 30,
        33 => 36,
        39 => 42,
        48 => 50,
        53 => 57,
        60 => 62,
        _ => view.format,
    };
    let value = if format::size(format) == format::size(view.format) { value } else { [0; 4] };
    clear(view, format, value, None);
}
extern "win64" fn clear_depth(_this: Word, view: Word, what: u32, depth: f32, stencil: u8) {
    let Some(view) = maybe_of(view).and_then(|v| v.view()).filter(|v| v.of == ViewOf::Depth) else { return };
    let Some(r) = view.resource.resource() else { return };
    for (number, _) in view.parts() {
        resource::clear_depth(r.memory(), &r.layout, number, view.format, (what & 1 != 0).then_some(depth), (what & 2 != 0).then_some(stencil));
    }
}
extern "win64" fn clear_view(_this: Word, view: Word, colour: *const [f32; 4], places: *const [i32; 4], count: u32) {
    let Some(view) = maybe_of(view).and_then(|v| v.view()).filter(|v| v.format != 0 && v.of != ViewOf::Resource) else { return };
    let places: Vec<Rectangle> = if places.is_null() { Vec::new() } else { (0..count as usize).map(|n| rectangle(get(places.wrapping_add(n)))).collect() };
    let value = get(colour);
    if view.of == ViewOf::Depth {
        // Only plain depths, and all of them, as Direct3D has it.
        if let Some(r) = view.resource.resource().filter(|_| places.is_empty()) {
            view.parts().iter().for_each(|p| { resource::clear_depth(r.memory(), &r.layout, p.0, view.format, Some(value[0]), None); });
        }
        return;
    }
    clear(view, view.format, colour_for(view.format, value), (!places.is_empty()).then_some(&places));
}
extern "win64" fn make_smaller(this: Word, view: Word) {
    let Some(view) = maybe_of(view).and_then(|v| v.view()).filter(|v| v.of == ViewOf::Resource) else { return };
    let Some(r) = view.resource.resource().filter(|r| r.misc & 1 != 0) else { return };
    let layers = if view.dimension == Dimension::Three { 0..1 } else { view.first_layer..view.first_layer + view.layers };
    resource::shrink(r.memory(), &r.layout, view.format, view.first_level..view.first_level + view.levels, layers, tables(this));
}
/// All sizes are always there.
extern "win64" fn set_least_size(_this: Word, _resource: Word, _least: f32) {}
extern "win64" fn least_size(_this: Word, _resource: Word) -> f32 {
    0.0
}

// Questions.

extern "win64" fn begin(this: Word, query: Word) {
    if let Some(query) = maybe_of(query).and_then(|q| q.query()) {
        query.from.set(of(this).context().counts.get());
        query.to.set(None);
    }
}
extern "win64" fn end(this: Word, query: Word) {
    if let Some(query) = maybe_of(query).and_then(|q| q.query()) {
        query.to.set(Some(of(this).context().counts.get()));
        let mut now = 0;
        time::counter(&mut now);
        query.time.set(now);
    }
}
extern "win64" fn get_data(_this: Word, query: Word, to: *mut u8, count: u32, _flags: u32) -> u32 {
    maybe_of(query).and_then(|q| q.query()).map_or(INVALID, |q| answer(q, to, count))
}
extern "win64" fn flush(_this: Word) {}
extern "win64" fn zero(_this: Word) -> u32 {
    0
}
/// There is no device that makes lists, so there are none.
extern "win64" fn run_list(_this: Word, _list: Word, _again: u32) {}
extern "win64" fn finish_list(_this: Word, _again: u32, to: *mut Word) -> u32 {
    maybe(to, 0);
    INVALID_CALL
}
extern "win64" fn forget<const N: usize>(_: Unread<N>) {}
extern "win64" fn swap_state(_this: Word, _state: Word, to: *mut Word) {
    maybe(to, 0);
}

pub static CONTEXT: Table<134> = table![
    query_interface, add_ref, release, get_device, get_own, set_own, set_own_object,
    set_constants::<VERTEX>, set_resources::<PIXEL>, set_shader::<PIXEL>, set_samplers::<PIXEL>, set_shader::<VERTEX>, draw_indexed, draw, map, unmap,
    set_constants::<PIXEL>, set_layout, set_vertices, set_indices, draw_indexed_instanced, draw_instanced, set_constants::<GEOMETRY>, set_shader::<GEOMETRY>,
    set_topology, set_resources::<VERTEX>, set_samplers::<VERTEX>, begin, end, get_data, set_predicate, set_resources::<GEOMETRY>, set_samplers::<GEOMETRY>,
    set_targets, set_targets_and_unordered, set_blend, set_depth_stencil, set_captures, draw_captured, draw_indexed_by, draw_by, dispatch, dispatch_by,
    set_raster, set_viewports, set_scissors, copy_part, copy_resource, update, copy_count, clear_target, clear_unordered_words, clear_unordered_floats,
    clear_depth, make_smaller, set_least_size, least_size, resolve, run_list,
    set_resources::<HULL>, set_shader::<HULL>, set_samplers::<HULL>, set_constants::<HULL>,
    set_resources::<DOMAIN>, set_shader::<DOMAIN>, set_samplers::<DOMAIN>, set_constants::<DOMAIN>,
    set_resources::<COMPUTE>, set_compute_unordered, set_shader::<COMPUTE>, set_samplers::<COMPUTE>, set_constants::<COMPUTE>,
    get_constants::<VERTEX>, get_resources::<PIXEL>, get_shader::<PIXEL>, get_samplers::<PIXEL>, get_shader::<VERTEX>, get_constants::<PIXEL>, get_layout,
    get_vertices, get_indices, get_constants::<GEOMETRY>, get_shader::<GEOMETRY>, get_topology, get_resources::<VERTEX>, get_samplers::<VERTEX>,
    get_predicate, get_resources::<GEOMETRY>, get_samplers::<GEOMETRY>, get_targets, get_targets_and_unordered, get_blend, get_depth_stencil, get_captures,
    get_raster, get_viewports, get_scissors,
    get_resources::<HULL>, get_shader::<HULL>, get_samplers::<HULL>, get_constants::<HULL>,
    get_resources::<DOMAIN>, get_shader::<DOMAIN>, get_samplers::<DOMAIN>, get_constants::<DOMAIN>,
    get_resources::<COMPUTE>, get_compute_unordered, get_shader::<COMPUTE>, get_samplers::<COMPUTE>, get_constants::<COMPUTE>,
    clear_state, flush, zero, zero, finish_list,
    copy_part_1, update_1, forget::<2>, forget::<2>,
    set_constants_1::<VERTEX>, set_constants_1::<HULL>, set_constants_1::<DOMAIN>, set_constants_1::<GEOMETRY>, set_constants_1::<PIXEL>, set_constants_1::<COMPUTE>,
    get_constants_1::<VERTEX>, get_constants_1::<HULL>, get_constants_1::<DOMAIN>, get_constants_1::<GEOMETRY>, get_constants_1::<PIXEL>, get_constants_1::<COMPUTE>,
    swap_state, clear_view, forget::<4>,
];
