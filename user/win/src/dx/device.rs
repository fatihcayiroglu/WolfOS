//! ID3D11Device: makes textures, views of them, shaders and states, and says
//! what WolfDX can do.

use alloc::{boxed::Box, vec, vec::Vec};
use core::cell::{Cell, RefCell};

use super::context::Context;
use super::object::*;
use crate::Word;
use crate::raw::{bytes, get, maybe, put, room};
use crate::text;
use wolfos_wolfdx::draw::{Attribute, Blend, Counts, DepthStencil, Face, Raster, Target};
use wolfos_wolfdx::format::{self, Seen, Tables};
use wolfos_wolfdx::resource::{self, Layout, Part};
use wolfos_wolfdx::run::View as Seeing;
use wolfos_wolfdx::shader::{self, Element, Shader, Stage};
use wolfos_wolfdx::texture::{self, Dimension, Level, Memory, Sampler, Texture};

/// D3D_FEATURE_LEVEL_10_0: what is here is all of that. The next ones want
/// several samples for each pixel, and tessellation.
pub const LEVEL: u32 = 0xa000;
const MODEL: u32 = 40;
/// The longest side of a texture, and of a deep one.
const LONGEST: u32 = 8192;
const DEEPEST: u32 = 2048;
const MOST_LAYERS: u32 = 512;

/// D3D11_BIND_*
pub mod bind {
    pub const VERTICES: u32 = 1;
    pub const INDICES: u32 = 2;
    pub const CONSTANTS: u32 = 4;
    pub const RESOURCE: u32 = 8;
    pub const CAPTURE: u32 = 0x10;
    pub const TARGET: u32 = 0x20;
    pub const DEPTH: u32 = 0x40;
    pub const UNORDERED: u32 = 0x80;
}

pub struct Device {
    pub level: u32,
    pub flags: u32,
    pub tables: Tables,
    pub context: RefCell<Option<Held>>,
    /// How many pictures may wait; it is only kept.
    pub latency: Cell<u32>,
    raises: Cell<u32>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Shape {
    Buffer,
    One,
    Two,
    Three,
}
pub struct Resource {
    pub shape: Shape,
    pub sides: [u32; 3],
    /// Of a buffer nothing but one layer without sizes.
    pub layout: Layout,
    bytes: usize,
    memory: Box<[Cell<u128>]>,
    /// 0: for the pipeline, 1: never changes, 2: the program writes, 3: both.
    pub usage: u32,
    pub bind: u32,
    pub cpu: u32,
    pub misc: u32,
    /// Bytes of a record.
    pub stride: u32,
    /// How far vertices that were captured fill it.
    pub filled: Cell<usize>,
    /// The picture of a swap chain, which may be seen as others of its family.
    pub shown: bool,
    important: Cell<u32>,
}
impl Resource {
    pub fn memory(&self) -> Memory<'_> {
        // SAFETY: a `Cell<u128>` is sixteen of bytes, for which any place will do.
        let all = unsafe { core::slice::from_raw_parts(self.memory.as_ptr().cast::<Cell<u8>>(), self.memory.len() * 16) };
        &all[..self.bytes]
    }
    pub fn is_surface(&self) -> bool {
        self.shape == Shape::Two && self.layout.levels.len() == 1 && self.layout.layers == 1
    }
    fn count_levels(&self) -> u32 {
        self.layout.levels.len() as u32
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum ViewOf {
    Resource,
    Target,
    Depth,
    Unordered,
}
pub struct View {
    pub of: ViewOf,
    pub resource: Held,
    pub format: u32,
    pub dimension: Dimension,
    is_array: bool,
    pub first_level: u32,
    pub levels: u32,
    /// Layers, or slices of a deep one.
    pub first_layer: u32,
    pub layers: u32,
    /// Of a buffer: from which element, how many, how large; and does a shader
    /// name its bytes itself, by records or without?
    first: u32,
    count: u32,
    size: u32,
    records: Option<u32>,
    counter: Option<Cell<u32>>,
    pub flags: u32,
    described: [u32; 7],
}

/// Which registers go to memory.
pub struct Captures {
    pub entries: Vec<(u32, Option<u32>, u8, u8, usize)>,
    pub strides: [u32; 4],
    pub drawn: Option<u32>,
}
pub struct InputLayout {
    pub attributes: Vec<Attribute>,
}
pub struct Blending {
    pub to_coverage: bool,
    independent: bool,
    pub targets: [Blend; 8],
}
/// The states, and how the program described them.
pub enum State {
    Blend(Blending),
    Raster(Raster, [u32; 11]),
    DepthStencil(DepthStencil, [u32; 13]),
    Sampler(Sampler, [u32; 13]),
}

pub struct Query {
    pub what: u32,
    flags: u32,
    pub from: Cell<Counts>,
    /// Nothing before it has ended for the first time.
    pub to: Cell<Option<Counts>>,
    pub time: Cell<u64>,
}
impl Query {
    pub fn is_predicate(&self) -> bool {
        matches!(self.what, 5 | 7 | 9 | 11 | 13 | 15)
    }
    /// What came of it, in the words the program is given; and how many bytes.
    fn result(&self) -> (Vec<u64>, usize) {
        let (from, to) = (self.from.get(), self.to.get().unwrap_or_default());
        let less = |n: fn(&Counts) -> u64| n(&to).wrapping_sub(n(&from));
        let captured = |stream: usize| [0, 1].map(|n| to.captured[stream][n].wrapping_sub(from.captured[stream][n]));
        let over = |stream: usize| { let [written, wanted] = captured(stream); u64::from(written != wanted) };
        match self.what {
            0 => (vec![1], 4),
            1 => (vec![less(|c| c.samples)], 8),
            2 => (vec![self.time.get()], 8),
            // How often a second, and that nothing went wrong between.
            3 => (vec![10_000_000, 0], 16),
            4 => {
                let all = vec![
                    less(|c| c.vertices), less(|c| c.primitives), less(|c| c.vertex_runs), less(|c| c.geometry_runs), less(|c| c.geometry_primitives),
                    less(|c| c.clipper_in), less(|c| c.clipper_out), less(|c| c.pixel_runs), 0, 0, less(|c| c.compute_runs),
                ];
                (all, 88)
            }
            5 => (vec![u64::from(less(|c| c.samples) != 0)], 4),
            6 => (captured(0).to_vec(), 16),
            7 => (vec![(0..4).fold(0, |all, n| all | over(n))], 4),
            stream if stream % 2 == 0 => (captured((stream as usize - 8) / 2).to_vec(), 16),
            stream => (vec![over((stream as usize - 9) / 2)], 4),
        }
    }
    pub fn holds(&self) -> bool {
        self.result().0[0] != 0
    }
}

/// A new device, held by nobody.
pub fn make(adapter: &Object, flags: u32) -> &'static Object {
    let device = Device { level: LEVEL, flags, tables: Tables::default(), context: RefCell::new(None), latency: Cell::new(3), raises: Cell::new(0) };
    let object = Object::make(Kind::Device(Box::new(device)), Some(adapter));
    let context = Object::make(Kind::Context(Box::new(Context::new())), Some(object));
    *object.device().context.borrow_mut() = Some(Held::new(context));
    object
}

/// Hand out what was made, or only say that it could be.
fn hand(this: Word, kind: Kind, to: *mut Word) -> u32 {
    if to.is_null() {
        return 1;
    }
    Object::make(kind, Some(of(this))).give(to)
}

// Resources.

fn memory_for(count: usize) -> Option<Box<[Cell<u128>]>> {
    let count = count.div_ceil(16);
    let mut memory = Vec::new();
    memory.try_reserve_exact(count).ok()?;
    memory.resize(count, Cell::new(0));
    Some(memory.into_boxed_slice())
}
/// D3D11_SUBRESOURCE_DATA
#[repr(C)]
#[derive(Clone, Copy)]
struct Given {
    at: *const u8,
    row: u32,
    slice: u32,
}
/// One for every size of every layer.
fn bring(resource: &Resource, from: *const Given) {
    if from.is_null() {
        return;
    }
    let count = resource.count_levels() * resource.layout.layers;
    for n in 0..count.max(1) {
        let Given { at, row, slice } = get(from.wrapping_add(n as usize));
        write(resource, n, None, at, row as usize, slice as usize);
    }
}
/// Bring a program's bytes into a part; of a buffer the part's left and right.
pub fn write(resource: &Resource, number: u32, part: Option<Part>, from: *const u8, row: usize, slice: usize) {
    if from.is_null() {
        return;
    }
    if resource.shape == Shape::Buffer {
        let (first, end) = part.map_or((0, resource.bytes), |p| (p.from[0] as usize, p.to[0] as usize));
        if let Some(cells) = resource.memory().get(first..end) {
            cells.iter().zip(bytes(from, cells.len())).for_each(|(c, b)| c.set(*b));
        }
        return;
    }
    resource::update(resource.memory(), &resource.layout, number, part, row, slice, |at, count| bytes(from.wrapping_add(at), count));
}

struct New {
    shape: Shape,
    format: u32,
    sides: [u32; 3],
    levels: u32,
    layers: u32,
    usage: u32,
    bind: u32,
    cpu: u32,
    misc: u32,
    stride: u32,
}
/// D3D11_RESOURCE_MISC_*
const MIPS: u32 = 1;
const CUBE: u32 = 4;
const INDIRECT: u32 = 0x10;
const RAW: u32 = 0x20;
const RECORDS: u32 = 0x40;
const CLAMP: u32 = 0x80;

/// Check what goes together, as Direct3D says it.
fn new_resource(new: &New, has_data: bool) -> Result<Resource, u32> {
    let buffer = new.shape == Shape::Buffer;
    let fine = match new.usage {
        0 => new.cpu == 0,
        1 => new.cpu == 0 && has_data,
        // D3D11_CPU_ACCESS_WRITE 0x10000 and READ 0x20000
        2 => new.cpu == 0x1_0000 && new.bind != 0 && new.bind & (bind::TARGET | bind::DEPTH | bind::UNORDERED | bind::CAPTURE) == 0,
        3 => new.cpu != 0 && new.cpu & !0x3_0000 == 0 && new.bind == 0,
        _ => false,
    };
    let known = MIPS | CUBE | INDIRECT | RAW | RECORDS | CLAMP;
    if !fine || new.bind & !0xff != 0 || new.misc & !known != 0 || new.sides.contains(&0) {
        return Err(INVALID);
    }
    // An immutable one is only read.
    if new.usage == 1 && new.bind & (bind::TARGET | bind::DEPTH | bind::UNORDERED | bind::CAPTURE) != 0 {
        return Err(INVALID);
    }
    if buffer {
        let size = new.sides[0];
        let constant = new.bind & bind::CONSTANTS != 0;
        if constant && (new.bind != bind::CONSTANTS || !size.is_multiple_of(16) || size > 65536)
            || new.misc & (MIPS | CUBE) != 0
            || new.misc & RECORDS != 0 && (new.stride == 0 || !new.stride.is_multiple_of(4) || new.stride > 2048 || !size.is_multiple_of(new.stride) || new.misc & RAW != 0)
        {
            return Err(INVALID);
        }
    } else {
        let depths = format::depth(new.format).is_some();
        let typeless = format::seen(new.format) == Seen::Typeless;
        let block = format::block(new.format);
        let can_be_depth = depths || matches!(new.format, 19 | 39 | 44 | 53);
        let deep = new.shape == Shape::Three;
        if !format::known(new.format)
            || new.sides.iter().any(|&s| s > if deep { DEEPEST } else { LONGEST })
            || new.layers == 0 || new.layers > MOST_LAYERS
            || new.bind & (bind::VERTICES | bind::INDICES | bind::CONSTANTS | bind::CAPTURE) != 0
            || new.bind & bind::DEPTH != 0 && (!can_be_depth || deep)
            || new.bind & bind::TARGET != 0 && !typeless && !format::is_target(new.format)
            || new.bind & bind::RESOURCE != 0 && depths && !typeless
            || new.misc & (INDIRECT | RAW | RECORDS) != 0
            || new.misc & CUBE != 0 && (new.shape != Shape::Two || !new.layers.is_multiple_of(6) || new.sides[0] != new.sides[1])
            || new.misc & MIPS != 0 && new.bind & (bind::TARGET | bind::RESOURCE) != bind::TARGET | bind::RESOURCE
            || block == 4 && (!new.sides[0].is_multiple_of(4) || !new.sides[1].is_multiple_of(4))
            || new.usage == 2 && (new.levels != 1 || new.layers != 1)
        {
            return Err(INVALID);
        }
    }
    let layout = if buffer { Layout::default() } else { Layout::new(new.format, new.sides, new.levels, new.layers).ok_or(INVALID)? };
    let bytes = if buffer { new.sides[0] as usize } else { layout.size() };
    let memory = memory_for(bytes).ok_or(NO_MEMORY)?;
    Ok(Resource {
        shape: new.shape, sides: new.sides, layout, bytes, memory, usage: new.usage, bind: new.bind, cpu: new.cpu, misc: new.misc, stride: new.stride,
        filled: Cell::new(0), shown: false, important: Cell::new(0),
    })
}
fn make_resource(this: Word, new: &New, data: *const Given, to: *mut Word) -> u32 {
    maybe(to, 0);
    match new_resource(new, !data.is_null()) {
        Ok(resource) => {
            bring(&resource, data);
            hand(this, Kind::Resource(resource), to)
        }
        Err(code) => code,
    }
}
/// The picture of a swap chain.
pub fn picture(format: u32, width: u32, height: u32, bind: u32) -> Result<Resource, u32> {
    let new = New { shape: Shape::Two, format, sides: [width, height, 1], levels: 1, layers: 1, usage: 0, bind, cpu: 0, misc: 0, stride: 0 };
    new_resource(&new, false).map(|r| Resource { shown: true, ..r })
}
extern "win64" fn create_buffer(this: Word, from: *const [u32; 6], data: *const Given, to: *mut Word) -> u32 {
    let [size, usage, bind, cpu, misc, stride] = get(from);
    make_resource(this, &New { shape: Shape::Buffer, format: 0, sides: [size, 1, 1], levels: 1, layers: 1, usage, bind, cpu, misc, stride }, data, to)
}
extern "win64" fn create_texture_1(this: Word, from: *const [u32; 8], data: *const Given, to: *mut Word) -> u32 {
    let [width, levels, layers, format, usage, bind, cpu, misc] = get(from);
    make_resource(this, &New { shape: Shape::One, format, sides: [width, 1, 1], levels, layers, usage, bind, cpu, misc, stride: 0 }, data, to)
}
extern "win64" fn create_texture_2(this: Word, from: *const [u32; 11], data: *const Given, to: *mut Word) -> u32 {
    let [width, height, levels, layers, format, samples, quality, usage, bind, cpu, misc] = get(from);
    if (samples, quality) != (1, 0) {
        maybe(to, 0);
        return INVALID;
    }
    make_resource(this, &New { shape: Shape::Two, format, sides: [width, height, 1], levels, layers, usage, bind, cpu, misc, stride: 0 }, data, to)
}
extern "win64" fn create_texture_3(this: Word, from: *const [u32; 9], data: *const Given, to: *mut Word) -> u32 {
    let [width, height, depth, levels, format, usage, bind, cpu, misc] = get(from);
    make_resource(this, &New { shape: Shape::Three, format, sides: [width, height, depth], levels, layers: 1, usage, bind, cpu, misc, stride: 0 }, data, to)
}
/// The description a resource was made by, for each shape.
extern "win64" fn resource_desc(this: Word, to: *mut u8) {
    let Some(r) = of(this).resource() else { return };
    let [width, height, depth] = r.sides;
    let (levels, layers, format) = (r.count_levels(), r.layout.layers, r.layout.format);
    let rest = [r.usage, r.bind, r.cpu, r.misc];
    match r.shape {
        Shape::Buffer => put(to.cast(), [width, rest[0], rest[1], rest[2], rest[3], r.stride]),
        Shape::One => put(to.cast(), ([width, levels, layers, format], rest)),
        Shape::Two => put(to.cast(), ([width, height, levels, layers, format, 1, 0], rest)),
        Shape::Three => put(to.cast(), ([width, height, depth, levels, format], rest)),
    }
}
extern "win64" fn resource_type(this: Word, to: *mut u32) {
    // D3D11_RESOURCE_DIMENSION_*
    put(to, of(this).resource().map_or(0, |r| r.shape as u32 + 1));
}
pub extern "win64" fn set_important(this: Word, how: u32) {
    if let Some(r) = of(this).resource() {
        r.important.set(how);
    }
}
pub extern "win64" fn important(this: Word) -> u32 {
    of(this).resource().map_or(0, |r| r.important.get())
}

// Views.

/// The numbers a description has beside the format and the dimension, by what
/// they mean: levels, layers or elements, flags.
fn new_view(of: ViewOf, object: &Object, from: *const u32) -> Option<View> {
    let r = object.resource()?;
    let wanted = match of {
        ViewOf::Resource => bind::RESOURCE,
        ViewOf::Target => bind::TARGET,
        ViewOf::Depth => bind::DEPTH,
        ViewOf::Unordered => bind::UNORDERED,
    };
    if r.bind & wanted == 0 {
        return None;
    }
    let all_layers = if r.shape == Shape::Three { r.sides[2] } else { r.layout.layers };
    // The dimensions of depth views are numbered without the buffer.
    let less = u32::from(of == ViewOf::Depth);
    let word = |n: usize| get(from.wrapping_add(n));
    let rest = u32::MAX;
    let (mut format, dimension, numbers, flags) = if from.is_null() {
        let array = all_layers > 1;
        let dimension = match r.shape {
            Shape::Buffer => 1,
            Shape::One => 2 + u32::from(array),
            Shape::Two if of == ViewOf::Resource && r.misc & CUBE != 0 => if r.layout.layers > 6 { 10 } else { 9 },
            Shape::Two => 4 + u32::from(array),
            Shape::Three => 8,
        };
        let numbers = match (of, dimension) {
            (_, 1) => [0, r.bytes as u32 / r.stride.max(1), 0, 0],
            (ViewOf::Resource, 10) => [0, rest, 0, r.layout.layers / 6],
            (ViewOf::Resource, _) => [0, rest, 0, rest],
            _ => [0, 0, rest, 0],
        };
        (0, dimension, numbers, 0)
    } else {
        let first = if less == 1 { 3 } else { 2 };
        (word(0), word(1) + less, [word(first), word(first + 1), word(first + 2), if of == ViewOf::Resource { word(first + 3) } else { 0 }], if less == 1 { word(2) } else { 0 })
    };
    let records = r.misc & RECORDS != 0;
    let is_raw = matches!((of, dimension), (ViewOf::Resource, 11) | (ViewOf::Unordered, 1)) && numbers[2] & 1 == 1;
    if format == 0 && r.shape != Shape::Buffer {
        format = r.layout.format;
    }
    let of_shape = match dimension {
        1 | 11 => Shape::Buffer,
        2 | 3 => Shape::One,
        4 | 5 | 9 | 10 => Shape::Two,
        8 if of != ViewOf::Depth => Shape::Three,
        _ => return None,
    };
    if of_shape != r.shape || dimension >= 9 && of != ViewOf::Resource || matches!(dimension, 9 | 10) && r.misc & CUBE == 0 {
        return None;
    }
    let mut view = View {
        of, resource: Held::new(object), format, dimension: Dimension::Buffer, is_array: matches!(dimension, 3 | 5 | 10), first_level: 0, levels: 1, first_layer: 0, layers: 1,
        first: 0, count: 0, size: 0, records: None, counter: None, flags, described: [0; 7],
    };
    if of_shape == Shape::Buffer {
        view.size = if records { r.stride } else if is_raw { 4 } else { format::size(format) as u32 };
        let fits = if records {
            format == 0 && !is_raw
        } else if is_raw {
            r.misc & RAW != 0 && format == 39
        } else {
            format::block(format) == 1 && format::seen(format) != Seen::Typeless
        };
        [view.first, view.count] = [numbers[0], numbers[1]];
        view.records = if records { Some(r.stride) } else if is_raw { Some(0) } else { None };
        let end = u64::from(view.first) + u64::from(view.count);
        if !fits || view.count == 0 || view.size == 0 || end * u64::from(view.size) > r.bytes as u64 {
            return None;
        }
        if of == ViewOf::Unordered && numbers[2] & 6 != 0 {
            view.counter = Some(Cell::new(0));
        }
    } else {
        let family = format::family(format) == format::family(r.layout.format);
        let same = format == r.layout.format;
        let typeless = format::seen(r.layout.format) == Seen::Typeless;
        let good = match of {
            ViewOf::Resource => format::seen(format) != Seen::Typeless && format::depth(format).is_none(),
            ViewOf::Target => format::is_target(format),
            ViewOf::Depth => format::depth(format).is_some(),
            ViewOf::Unordered => format::is_target(format),
        };
        if !(same || family && (typeless || r.shown)) || !good {
            return None;
        }
        view.dimension = match dimension {
            2 | 3 => Dimension::One,
            4 | 5 => Dimension::Two,
            8 => Dimension::Three,
            _ => Dimension::Cube,
        };
        // (first, how many) of so many, where all ones mean the others.
        let some = |first: u32, count: u32, of: u32| {
            let count = if count == rest { of.checked_sub(first)? } else { count };
            (count != 0 && first.checked_add(count)? <= of).then_some((first, count))
        };
        let (levels, layers) = if of == ViewOf::Resource {
            let layers = match dimension {
                9 => (0, 6),
                10 => (numbers[2], if numbers[3] == rest { (all_layers - numbers[2].min(all_layers)) / 6 * 6 } else { numbers[3].checked_mul(6)? }),
                3 | 5 => (numbers[2], numbers[3]),
                _ => (0, 1),
            };
            ((numbers[0], numbers[1]), layers)
        } else {
            ((numbers[0], 1), if matches!(dimension, 3 | 5 | 8) { (numbers[1], numbers[2]) } else { (0, 1) })
        };
        (view.first_level, view.levels) = some(levels.0, levels.1, r.count_levels())?;
        // A deep one has fewer slices in its smaller sizes.
        let there = if r.shape == Shape::Three { (r.sides[2] >> view.first_level).max(1) } else { all_layers };
        (view.first_layer, view.layers) = some(layers.0, layers.1, there)?;
        if of == ViewOf::Resource && dimension == 8 {
            view.layers = 1;
        }
    }
    let tail = match (of, dimension) {
        (_, 1 | 11) => [view.first, view.count, numbers[2] * u32::from(!from.is_null()), 0],
        (ViewOf::Resource, 10) => [view.first_level, view.levels, view.first_layer, view.layers / 6],
        (ViewOf::Resource, 3 | 5) => [view.first_level, view.levels, view.first_layer, view.layers],
        (ViewOf::Resource, _) => [view.first_level, view.levels, 0, 0],
        (_, 3 | 5 | 8) => [view.first_level, view.first_layer, view.layers, 0],
        _ => [view.first_level, 0, 0, 0],
    };
    view.described = if less == 1 { [format, dimension - 1, flags, tail[0], tail[1], tail[2], 0] } else { [format, dimension, tail[0], tail[1], tail[2], tail[3], 0] };
    Some(view)
}
impl View {
    /// For shaders: what they can read or write through it.
    pub fn seeing(&self) -> Seeing<'_> {
        let Some(r) = self.resource.resource() else { return Seeing::Nothing };
        let memory = r.memory();
        if self.dimension == Dimension::Buffer {
            let first = self.first as usize * self.size as usize;
            let memory = memory.get(first..first + self.count as usize * self.size as usize).unwrap_or_default();
            if let Some(record) = self.records {
                return Seeing::Buffer(texture::Buffer { memory, record, counter: self.counter.as_ref() });
            }
            let row = memory.len();
            let level = Level { at: 0, width: self.count, height: 1, depth: 1, row, slice: row };
            return Seeing::Texture(Texture { memory, format: self.format, dimension: Dimension::Buffer, levels: vec![level], layer: 0, layers: 1, is_array: false, last: RefCell::default() });
        }
        let deep = self.dimension == Dimension::Three;
        let (first, last) = (self.first_level as usize, (self.first_level + self.levels) as usize);
        let mut levels = r.layout.levels[first..last].to_vec();
        for level in &mut levels {
            level.at += self.first_layer as usize * if deep { level.slice } else { r.layout.layer };
            if deep && self.of == ViewOf::Unordered {
                level.depth = self.layers;
            }
        }
        Seeing::Texture(Texture {
            memory, format: self.format, dimension: self.dimension, levels, layer: r.layout.layer, layers: self.layers, is_array: self.is_array, last: RefCell::default(),
        })
    }
    /// For drawing in it.
    pub fn target(&self) -> Option<Target<'_>> {
        let r = self.resource.resource()?;
        let memory = r.memory();
        if self.dimension == Dimension::Buffer {
            let at = self.first as usize * self.size as usize;
            return Some(Target { memory, format: self.format, at, width: self.count, height: 1, row: 0, layer: 0, layers: 1 });
        }
        let level = r.layout.levels[self.first_level as usize];
        let layer = if self.dimension == Dimension::Three { level.slice } else { r.layout.layer };
        Some(Target { memory, format: self.format, at: level.at + self.first_layer as usize * layer, width: level.width, height: level.height, row: level.row, layer, layers: self.layers })
    }
    /// The numbers of its parts, each with the slices that are seen.
    pub fn parts(&self) -> Vec<(u32, Option<Part>)> {
        let Some(r) = self.resource.resource() else { return Vec::new() };
        let levels = r.count_levels();
        if self.dimension == Dimension::Three {
            let level = r.layout.levels[self.first_level as usize];
            let part = Part { from: [0, 0, self.first_layer], to: [level.width, level.height, self.first_layer + self.layers] };
            return vec![(self.first_level, Some(part))];
        }
        (self.first_layer..self.first_layer + self.layers).flat_map(|layer| (0..self.levels).map(move |n| (layer * levels + self.first_level + n, None))).collect()
    }
    /// The bytes of a buffer it shows, and how many each element has.
    pub fn span(&self) -> (usize, usize, usize) {
        let first = self.first as usize * self.size as usize;
        (first, first + self.count as usize * self.size as usize, self.size as usize)
    }
    pub fn counter(&self) -> Option<&Cell<u32>> {
        self.counter.as_ref()
    }
    /// Do both show some of the same?
    pub fn meets(&self, other: &View) -> bool {
        let overlap = |a: u32, n: u32, b: u32, m: u32| a < b + m && b < a + n;
        self.resource.same(&other.resource)
            && (self.dimension == Dimension::Buffer
                || overlap(self.first_level, self.levels, other.first_level, other.levels) && (self.dimension == Dimension::Three || overlap(self.first_layer, self.layers, other.first_layer, other.layers)))
    }
}
fn make_view(this: Word, what: ViewOf, resource: Word, from: *const u32, to: *mut Word) -> u32 {
    maybe(to, 0);
    match maybe_of(resource).and_then(|r| new_view(what, r, from)) {
        Some(view) => hand(this, Kind::View(view), to),
        None => INVALID,
    }
}
extern "win64" fn create_resource_view(this: Word, resource: Word, from: *const u32, to: *mut Word) -> u32 {
    make_view(this, ViewOf::Resource, resource, from, to)
}
extern "win64" fn create_unordered_view(this: Word, resource: Word, from: *const u32, to: *mut Word) -> u32 {
    make_view(this, ViewOf::Unordered, resource, from, to)
}
extern "win64" fn create_target_view(this: Word, resource: Word, from: *const u32, to: *mut Word) -> u32 {
    make_view(this, ViewOf::Target, resource, from, to)
}
extern "win64" fn create_depth_view(this: Word, resource: Word, from: *const u32, to: *mut Word) -> u32 {
    make_view(this, ViewOf::Depth, resource, from, to)
}
extern "win64" fn view_resource(this: Word, to: *mut Word) {
    put(to, of(this).view().map_or(0, |v| v.resource.given()));
}
extern "win64" fn view_desc(this: Word, to: *mut u32) {
    if let Some(view) = of(this).view() {
        // Those of resources and of depths have six words, the others five.
        let count = if matches!(view.of, ViewOf::Resource | ViewOf::Depth) { 6 } else { 5 };
        view.described[..count].iter().enumerate().for_each(|(n, v)| put(to.wrapping_add(n), *v));
    }
}

// Shaders.

/// The bytes of a container, whose length is in it.
fn code<'a>(from: *const u8, count: Word) -> &'a [u8] {
    if from.is_null() { &[] } else { bytes(from, count as usize) }
}
fn read_shader(from: *const u8, count: Word) -> Option<Shader> {
    let shader = shader::read(code(from, count)).ok()?;
    // Groups of threads are the one thing older devices may have more of.
    let fine = shader.model <= MODEL || shader.stage == Stage::Compute && shader.model <= 41;
    fine.then_some(shader)
}
fn make_shader(this: Word, stage: Stage, from: *const u8, count: Word, linkage: Word, to: *mut Word) -> u32 {
    maybe(to, 0);
    match read_shader(from, count).filter(|s| s.stage == stage && linkage == 0) {
        Some(shader) => hand(this, Kind::Shader(Box::new(shader), None), to),
        None => INVALID,
    }
}
macro_rules! shaders {
    ($($name:ident $stage:ident),*) => {
        $(extern "win64" fn $name(this: Word, from: *const u8, count: Word, linkage: Word, to: *mut Word) -> u32 {
            make_shader(this, Stage::$stage, from, count, linkage, to)
        })*
    };
}
shaders!(create_vertex Vertex, create_geometry Geometry, create_pixel Pixel, create_hull Hull, create_domain Domain, create_compute Compute);

fn named<'a>(all: &'a [Element], name: *const u8, index: u32) -> Option<&'a Element> {
    let name = text::narrow(name);
    all.iter().find(|e| e.index == index && e.name.eq_ignore_ascii_case(&name))
}
/// D3D11_SO_DECLARATION_ENTRY
#[repr(C)]
#[derive(Clone, Copy)]
struct Entry {
    stream: u32,
    name: *const u8,
    index: u32,
    first: u8,
    count: u8,
    slot: u8,
}
#[allow(clippy::too_many_arguments)]
extern "win64" fn create_capturing(
    this: Word, from: *const u8, count: Word, entries: *const Entry, entry_count: u32, strides: *const u32, stride_count: u32, drawn: u32, linkage: Word, to: *mut Word,
) -> u32 {
    maybe(to, 0);
    let Some(shader) = read_shader(from, count).filter(|s| matches!(s.stage, Stage::Vertex | Stage::Geometry) && linkage == 0) else { return INVALID };
    let mut captures = Captures { entries: Vec::new(), strides: [0; 4], drawn: (drawn != u32::MAX).then_some(drawn) };
    for n in 0..entry_count.min(512) as usize {
        let entry = get(entries.wrapping_add(n));
        if entry.slot > 3 || entry.stream != 0 || entry.count == 0 || entry.first + entry.count > 4 {
            return INVALID;
        }
        let (register, first) = if entry.name.is_null() {
            (None, 0)
        } else {
            let Some(element) = named(&shader.outputs, entry.name, entry.index) else { return INVALID };
            (Some(element.register), element.mask.trailing_zeros() as u8 + entry.first)
        };
        captures.entries.push((entry.stream, register, first, entry.count, entry.slot.into()));
        captures.strides[usize::from(entry.slot)] += u32::from(entry.count) * 4;
    }
    for n in 0..stride_count.min(4) as usize {
        let given = get(strides.wrapping_add(n));
        if given < captures.strides[n] {
            return INVALID;
        }
        captures.strides[n] = given;
    }
    hand(this, Kind::Shader(Box::new(shader), Some(captures)), to)
}

/// D3D11_INPUT_ELEMENT_DESC
#[repr(C)]
#[derive(Clone, Copy)]
struct InputElement {
    name: *const u8,
    index: u32,
    format: u32,
    slot: u32,
    offset: u32,
    by_instance: u32,
    rate: u32,
}
extern "win64" fn create_input_layout(this: Word, from: *const InputElement, count: u32, bytecode: *const u8, size: Word, to: *mut Word) -> u32 {
    maybe(to, 0);
    let Ok(shader) = shader::read(code(bytecode, size)) else { return INVALID };
    let mut attributes = Vec::new();
    let mut ends = [0u32; 32];
    for n in 0..count.min(32) as usize {
        let element = get(from.wrapping_add(n));
        let size = format::size(element.format) as u32;
        if element.slot > 31 || size == 0 || format::block(element.format) != 1 || format::seen(element.format) == Seen::Typeless || element.name.is_null() {
            return INVALID;
        }
        let end = &mut ends[element.slot as usize];
        // D3D11_APPEND_ALIGNED_ELEMENT
        let offset = if element.offset == u32::MAX { end.next_multiple_of(size.min(4)) } else { element.offset };
        *end = offset.saturating_add(size);
        if let Some(input) = named(&shader.inputs, element.name, element.index).filter(|i| i.register < 32) {
            attributes.push(Attribute { register: input.register, format: element.format, slot: element.slot as usize, offset, instances: (element.by_instance != 0).then_some(element.rate) });
        }
    }
    // Everything the shader reads must come from somewhere.
    if shader.inputs.iter().any(|i| i.system == 0 && !attributes.iter().any(|a| a.register == i.register)) {
        return INVALID;
    }
    hand(this, Kind::InputLayout(InputLayout { attributes }), to)
}

// States.

impl Default for Blending {
    fn default() -> Self {
        Self { to_coverage: false, independent: false, targets: [Blend::default(); 8] }
    }
}
fn new_blending(from: *const u32, later: bool) -> Option<Blending> {
    if from.is_null() {
        return Some(Blending::default());
    }
    let word = |n: usize| get(from.wrapping_add(n));
    let independent = word(1) != 0;
    let mut targets = [Blend::default(); 8];
    for (n, target) in targets.iter_mut().enumerate() {
        let n = if independent { n } else { 0 };
        let at = |k: usize| word(2 + n * if later { 10 } else { 8 } + k);
        let logic = later && at(1) != 0;
        let k = 1 + usize::from(later);
        *target = Blend {
            on: at(0) != 0,
            colour: [at(k), at(k + 1), at(k + 2)],
            alpha: [at(k + 3), at(k + 4), at(k + 5)],
            mask: at(if later { 9 } else { 7 }) as u8,
            logic: logic.then(|| at(8)),
        };
        // Colours are no factors for alpha.
        let factor = |f: u32| matches!(f, 1..=11 | 14..=19);
        let bad = |b: &Blend| !b.colour[..2].iter().chain(&b.alpha[..2]).all(|f| factor(*f)) || !(1..=5).contains(&b.colour[2]) || !(1..=5).contains(&b.alpha[2]) || b.alpha[..2].iter().any(|f| matches!(f, 3 | 4 | 9 | 10 | 16 | 17));
        if target.on && bad(target) || target.mask > 15 || logic && (target.on || at(8) > 15) {
            return None;
        }
    }
    Some(Blending { to_coverage: word(0) != 0, independent, targets })
}
extern "win64" fn create_blend(this: Word, from: *const u32, to: *mut Word) -> u32 {
    maybe(to, 0);
    new_blending(from, false).map_or(INVALID, |b| hand(this, Kind::State(State::Blend(b)), to))
}
extern "win64" fn create_blend_1(this: Word, from: *const u32, to: *mut Word) -> u32 {
    maybe(to, 0);
    new_blending(from, true).map_or(INVALID, |b| hand(this, Kind::State(State::Blend(b)), to))
}
fn make_raster(this: Word, from: *const u32, later: bool, to: *mut Word) -> u32 {
    maybe(to, 0);
    let mut words = [3, 3, 0, 0, 0, 0, 1, 0, 0, 0, 0];
    if !from.is_null() {
        (0..if later { 11 } else { 10 }).for_each(|n| words[n] = get(from.wrapping_add(n)));
    }
    // More than one sample without a target would be the next level's.
    if !matches!(words[0], 2 | 3) || !(1..=3).contains(&words[1]) || words[10] > 1 {
        return INVALID;
    }
    let raster = Raster {
        wireframe: words[0] == 2,
        cull: words[1],
        front_counter_clockwise: words[2] != 0,
        bias: words[3] as i32,
        bias_most: f32::from_bits(words[4]),
        bias_slope: f32::from_bits(words[5]),
        depth_clip: words[6] != 0,
        scissor: words[7] != 0,
    };
    hand(this, Kind::State(State::Raster(raster, words)), to)
}
extern "win64" fn create_raster(this: Word, from: *const u32, to: *mut Word) -> u32 {
    make_raster(this, from, false, to)
}
extern "win64" fn create_raster_1(this: Word, from: *const u32, to: *mut Word) -> u32 {
    make_raster(this, from, true, to)
}
extern "win64" fn create_depth_stencil(this: Word, from: *const [u32; 13], to: *mut Word) -> u32 {
    maybe(to, 0);
    // Enabled, all written, less, no stencil, both masks, and faces that keep.
    let words = if from.is_null() { [1, 1, 2, 0, 0xffff, 1, 1, 1, 8, 1, 1, 1, 8] } else { get(from) };
    let face = |n: usize| Face { fail: words[n], depth_fail: words[n + 1], pass: words[n + 2], comparison: words[n + 3] };
    let state = DepthStencil {
        depth: words[0] != 0, write: words[1] != 0, comparison: words[2], stencil: words[3] != 0, read_mask: words[4] as u8, write_mask: (words[4] >> 8) as u8, front: face(5), back: face(9),
    };
    let good = |f: &Face| [f.fail, f.depth_fail, f.pass, f.comparison].iter().all(|v| (1..=8).contains(v));
    if state.depth && !(1..=8).contains(&state.comparison) || state.stencil && !(good(&state.front) && good(&state.back)) {
        return INVALID;
    }
    hand(this, Kind::State(State::DepthStencil(state, words)), to)
}
extern "win64" fn create_sampler(this: Word, from: *const [u32; 13], to: *mut Word) -> u32 {
    maybe(to, 0);
    if from.is_null() {
        return INVALID;
    }
    let words = get(from);
    let float = |n: usize| f32::from_bits(words[n]);
    let filter = words[0];
    // The least or the most of what is there instead of the mean is a later
    // level's.
    if filter & !0xd5 != 0 || !words[1..4].iter().all(|a| (1..=5).contains(a)) || filter & 0x80 != 0 && !(1..=8).contains(&words[6]) || filter & 0x40 != 0 && !(1..=16).contains(&words[5]) {
        return INVALID;
    }
    let sampler = Sampler {
        min: filter & 0x10 != 0,
        mag: filter & 4 != 0,
        mip: filter & 1 != 0,
        probes: if filter & 0x40 != 0 { words[5] } else { 1 },
        compare: (filter & 0x80 != 0).then_some(words[6]),
        address: [words[1], words[2], words[3]],
        bias: float(4),
        least: float(11),
        most: float(12),
        border: [float(7), float(8), float(9), float(10)],
    };
    hand(this, Kind::State(State::Sampler(sampler, words)), to)
}
extern "win64" fn state_desc(this: Word, to: *mut u32) {
    let Kind::State(state) = &of(this).kind else { return };
    let give = |words: &[u32]| words.iter().enumerate().for_each(|(n, w)| put(to.wrapping_add(n), *w));
    match state {
        State::Blend(b) => give_blending(b, false, to),
        State::Raster(_, words) => give(&words[..10]),
        State::DepthStencil(_, words) | State::Sampler(_, words) => give(words),
    }
}
/// The later descriptions of blending and of the rasterizer.
extern "win64" fn state_desc_1(this: Word, to: *mut u32) {
    match &of(this).kind {
        Kind::State(State::Blend(b)) => give_blending(b, true, to),
        Kind::State(State::Raster(_, words)) => put(to.cast(), *words),
        _ => {}
    }
}
fn give_blending(b: &Blending, later: bool, to: *mut u32) {
    let mut words = vec![b.to_coverage.into(), b.independent.into()];
    for t in &b.targets {
        words.push(t.on.into());
        if later {
            words.push(t.logic.is_some().into());
        }
        words.extend(t.colour.iter().chain(&t.alpha));
        if later {
            words.push(t.logic.unwrap_or(4));
        }
        words.push(t.mask.into());
    }
    words.iter().enumerate().for_each(|(n, w)| put(to.wrapping_add(n), *w));
}

// Questions about what was drawn.

extern "win64" fn create_query(this: Word, from: *const [u32; 2], to: *mut Word) -> u32 {
    maybe(to, 0);
    let [what, flags] = get(from);
    if what > 15 {
        return INVALID;
    }
    hand(this, Kind::Query(Query { what, flags, from: Cell::default(), to: Cell::default(), time: Cell::new(0) }), to)
}
extern "win64" fn create_predicate(this: Word, from: *const [u32; 2], to: *mut Word) -> u32 {
    if !matches!(get(from)[0], 5 | 7 | 9 | 11 | 13 | 15) {
        maybe(to, 0);
        return INVALID;
    }
    create_query(this, from, to)
}
extern "win64" fn query_size(this: Word) -> u32 {
    of(this).query().map_or(0, |q| q.result().1 as u32)
}
extern "win64" fn query_desc(this: Word, to: *mut [u32; 2]) {
    if let Some(query) = of(this).query() {
        put(to, [query.what, query.flags]);
    }
}
/// Everything is done when it is asked for, so every answer is there.
pub fn answer(query: &Query, to: *mut u8, count: u32) -> u32 {
    if query.to.get().is_none() {
        return INVALID_CALL;
    }
    let (words, size) = query.result();
    if to.is_null() {
        return OK;
    }
    if (count as usize) < size {
        return INVALID;
    }
    let all: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).take(size).collect();
    room(to, size).copy_from_slice(&all);
    OK
}

// What there is.

extern "win64" fn create_deferred(_this: Word, _flags: u32, to: *mut Word) -> u32 {
    maybe(to, 0);
    NOT_THERE
}
/// Those that give an object in the third and the fourth word.
extern "win64" fn none_in_2(_this: Word, _a: Word, to: *mut Word) -> u32 {
    maybe(to, 0);
    NOT_THERE
}
extern "win64" fn none_in_3(_this: Word, _a: Word, _b: Word, to: *mut Word) -> u32 {
    maybe(to, 0);
    NOT_THERE
}
extern "win64" fn create_linkage(_this: Word, to: *mut Word) -> u32 {
    maybe(to, 0);
    NOT_THERE
}
/// D3D11_FORMAT_SUPPORT_*
fn support(format: u32) -> u32 {
    if !format::known(format) {
        return 0;
    }
    let (block, seen) = (format::block(format), format::seen(format));
    let depth = format::depth(format).is_some();
    let typeless = seen == Seen::Typeless;
    let floats = seen == Seen::Float;
    let mut all = 0x20 | 0x80 | 0x1000 | 0x2_0000 | 0x10_0000;
    if block == 1 {
        all |= 0x10;
    }
    if !depth {
        all |= 0x40;
    }
    if depth {
        all |= 0x1_0000;
    } else if !typeless {
        all |= 0x100;
        if block == 1 {
            all |= 1 | 2;
        }
        if floats {
            all |= 0x200 | 0x80_0000;
        }
        // R32_FLOAT, R24_UNORM_X8, R16_UNORM and the float of the 64 bit one
        if matches!(format, 21 | 41 | 46 | 56) {
            all |= 0x400 | 0x400_0000;
        }
        if format::is_target(format) {
            all |= 0x4000 | 0x200_0000;
            if floats {
                all |= 0x8000 | 0x2000;
            }
        }
    }
    // The indices, and what a screen shows.
    if matches!(format, 42 | 57) {
        all |= 4;
    }
    if matches!(format, 2 | 3 | 4 | 6 | 7 | 8 | 16 | 17 | 18 | 41 | 42 | 43) {
        all |= 8;
    }
    if super::chain::can_be_shown(format) {
        all |= 0x8_0000;
    }
    all
}
extern "win64" fn check_format(_this: Word, format: u32, to: *mut u32) -> u32 {
    let all = support(format);
    maybe(to, all);
    if all == 0 { FAIL } else { OK }
}
extern "win64" fn check_samples(_this: Word, format: u32, count: u32, to: *mut u32) -> u32 {
    put(to, u32::from(count == 1 && format::known(format)));
    if count == 0 { FAIL } else { OK }
}
extern "win64" fn counter_info(_this: Word, to: *mut [u32; 3]) {
    put(to, [0; 3]);
}
extern "win64" fn check_feature(_this: Word, what: u32, to: *mut u32, size: u32) -> u32 {
    // Each is so many words, of which the first ones say yes to something.
    let words: &[u32] = match what {
        // THREADING: neither at the same time nor lists made by a driver.
        0 => &[0, 0],
        // DOUBLES
        1 => &[0],
        2 | 3 if size == 8 => {
            let format = get(to);
            // FORMAT_SUPPORT2: atomic operations on whole numbers, and loads
            // and stores of what can be drawn in.
            let more = if matches!(format, 42 | 43) { 0xff } else if format::known(format) && format::is_target(format) { 0xc0 } else { 0 };
            put(to.wrapping_add(1), if what == 2 { support(format) } else { more });
            return if format::known(format) { OK } else { FAIL };
        }
        // D3D10_X: shaders for groups of threads, and buffers of records.
        4 => &[1],
        // D3D11_OPTIONS: logic operations, ..., discarding, updating with
        // flags, clearing views, copies within one, parts of constants and
        // where they begin, and writing while others are read.
        5 => &[1, 0, 0, 0, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0],
        // ARCHITECTURE_INFO: no tiles.
        6 => &[0],
        // D3D9_OPTIONS: sides that are no power of two.
        7 => &[1],
        // MIN_PRECISION: always 32 bits.
        8 => &[0, 0],
        9 => &[1],
        11 => &[1],
        12 => &[0],
        13 => &[1, 1, 1, 1],
        _ => return INVALID,
    };
    if size as usize != words.len() * 4 {
        return INVALID;
    }
    words.iter().enumerate().for_each(|(n, w)| put(to.wrapping_add(n), *w));
    OK
}
extern "win64" fn level(this: Word) -> u32 {
    of(this).device().level
}
extern "win64" fn flags(this: Word) -> u32 {
    of(this).device().flags
}
extern "win64" fn why_gone(_this: Word) -> u32 {
    OK
}
extern "win64" fn get_context(this: Word, to: *mut Word) {
    put(to, of(this).device().context.borrow().as_ref().map_or(0, |c| c.given()));
}
extern "win64" fn set_raises(this: Word, how: u32) -> u32 {
    of(this).device().raises.set(how);
    OK
}
extern "win64" fn raises(this: Word) -> u32 {
    of(this).device().raises.get()
}

macro_rules! table {
    ($($f:expr),* $(,)?) => { Table([$($f as *const ()),*]) };
}
pub(super) use table;

pub static DEVICE: Table<50> = table![
    query_interface, add_ref, release, create_buffer, create_texture_1, create_texture_2, create_texture_3, create_resource_view, create_unordered_view,
    create_target_view, create_depth_view, create_input_layout, create_vertex, create_geometry, create_capturing, create_pixel, create_hull, create_domain,
    create_compute, create_linkage, create_blend, create_depth_stencil, create_raster, create_sampler, create_query, create_predicate, none_in_2,
    create_deferred, none_in_3, check_format, check_samples, counter_info, not_there::<10>, check_feature, get_own, set_own, set_own_object, level, flags,
    why_gone, get_context, set_raises, raises, get_context, create_deferred, create_blend_1, create_raster_1, not_there::<8>, none_in_3, not_there::<5>,
];
pub static CHILD: Table<7> = table![query_interface, add_ref, release, get_device, get_own, set_own, set_own_object];
pub static RESOURCE: Table<11> =
    table![query_interface, add_ref, release, get_device, get_own, set_own, set_own_object, resource_type, set_important, important, resource_desc];
pub static VIEW: Table<9> = table![query_interface, add_ref, release, get_device, get_own, set_own, set_own_object, view_resource, view_desc];
pub static STATE: Table<9> = table![query_interface, add_ref, release, get_device, get_own, set_own, set_own_object, state_desc, state_desc_1];
pub static QUERY: Table<9> = table![query_interface, add_ref, release, get_device, get_own, set_own, set_own_object, query_size, query_desc];
