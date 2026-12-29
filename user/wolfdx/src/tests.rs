//! Whole draws and dispatches, with shaders that another program compiled.

use std::cell::Cell;
use std::vec::Vec;
use std::{vec, format as text};

use crate::draw::*;
use crate::format::{self, Tables};
use crate::run::{Bound, View};
use crate::shader::{self, Shader};
use crate::texture::{Buffer, Dimension, Level, Memory, Sampler, Texture};

macro_rules! shader {
    ($name:literal) => {
        shader::read(include_bytes!(concat!("../testdata/shaders/", $name, ".dxbc"))).unwrap()
    };
}
fn cells(bytes: &mut [u8]) -> &[Cell<u8>] {
    Cell::from_mut(bytes).as_slice_of_cells()
}
fn floats(all: &[f32]) -> Vec<u8> {
    all.iter().flat_map(|v| v.to_le_bytes()).collect()
}
fn words(all: &[u32]) -> Vec<u8> {
    all.iter().flat_map(|v| v.to_le_bytes()).collect()
}
fn bound<'a>(tables: &'a Tables) -> Bound<'a> {
    Bound { tables, constants: vec![], samplers: vec![], resources: vec![], unordered: &[] }
}
fn flat<'a>(memory: Memory<'a>, format: u32, width: u32, height: u32) -> Texture<'a> {
    let row = width as usize * format::size(format);
    let level = Level { at: 0, width, height, depth: 1, row, slice: row * height as usize };
    Texture { memory, format, dimension: Dimension::Two, levels: vec![level], layer: 0, layers: 1, is_array: false, last: Default::default() }
}
fn target<'a>(memory: Memory<'a>, format: u32, width: u32, height: u32) -> Target<'a> {
    Target { memory, format, at: 0, width, height, row: width as usize * format::size(format), layer: 0, layers: 1 }
}
fn pipeline<'a>(tables: &'a Tables, vertex: &'a Shader, pixel: Option<&'a Shader>, target: Target<'a>) -> Pipeline<'a> {
    Pipeline {
        tables,
        vertex: Program { shader: vertex, bound: bound(tables) },
        geometry: None,
        pixel: pixel.map(|shader| Program { shader, bound: bound(tables) }),
        capture: None,
        attributes: vec![],
        streams: vec![],
        indices: None,
        topology: 4,
        raster: Raster::default(),
        viewports: vec![Viewport { x: 0.0, y: 0.0, width: target.width as f32, height: target.height as f32, near: 0.0, far: 1.0 }],
        scissors: vec![],
        depth_stencil: DepthStencil::default(),
        stencil: 0,
        blends: [Blend::default(); 8],
        factor: [1.0; 4],
        to_coverage: false,
        sample_mask: u32::MAX,
        targets: vec![Some(target)],
        depth: None,
        depth_kept: false,
        stencil_kept: false,
    }
}
fn call(count: u32) -> Draw {
    Draw { count, instances: 1, ..Draw::default() }
}
const PLAIN: [Attribute; 3] = [
    Attribute { register: 0, format: 6, slot: 0, offset: 0, instances: None },
    Attribute { register: 1, format: 2, slot: 0, offset: 12, instances: None },
    Attribute { register: 2, format: 16, slot: 0, offset: 28, instances: None },
];
/// A matrix that changes nothing, a tint, and four colours.
fn scene() -> Vec<u8> {
    let mut all = vec![0.0; 36];
    (0..4).for_each(|n| all[n * 5] = 1.0);
    all[16..20].fill(1.0);
    all[20..].copy_from_slice(&[1.0, 0.0, 0.0, 0.5, 0.0, 1.0, 0.0, 0.5, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0]);
    floats(&all)
}

#[test]
fn all_shaders_are_read() {
    let two = shader!("ps_two");
    assert!(two.discards && two.writes_depth);
    assert_eq!(shader!("cs_sums").group, [4, 2, 1]);
    let square = shader!("gs_square");
    assert_eq!((square.most, square.topology), (4, 5));
}

#[test]
fn a_shader_that_was_cut_off_or_changed_is_refused_or_harmless() {
    let good = include_bytes!("../testdata/shaders/cs_ways.dxbc");
    for length in (0..good.len()).step_by(4) {
        assert!(shader::read(&good[..length]).is_err());
    }
    let tables = Tables::default();
    let mut seed = 7u32;
    for which in [&include_bytes!("../testdata/shaders/cs_sums.dxbc")[..], &include_bytes!("../testdata/shaders/cs_numbers.dxbc")[..]] {
        for _ in 0..3000 {
            let mut bad = which.to_vec();
            for _ in 0..3 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                // Not the length of the whole, or it would always be refused.
                let at = 32 + seed as usize / 7 % (bad.len() - 32);
                bad[at] = (seed >> 23) as u8;
            }
            if let Ok(shader) = shader::read(&bad)
                // Nothing that may go round for ever.
                && !shader.ops.iter().any(|op| op.code == 48)
                && shader.group.iter().product::<u32>() < 64
            {
                let mut memory = vec![1; 256];
                let memory = cells(&mut memory);
                let buffer = || View::Buffer(Buffer { memory, record: 16, counter: None });
                let mut bound = bound(&tables);
                bound.resources = (0..5).map(|_| buffer()).collect();
                let unordered = [buffer(), buffer(), buffer(), buffer()];
                bound.unordered = &unordered;
                dispatch(&Program { shader: &shader, bound }, [1, 1, 1]);
            }
        }
    }
}

#[test]
fn a_triangle_with_colours() {
    let tables = Tables::default();
    let (vertex, pixel) = (shader!("vs_plain"), shader!("ps_colour"));
    let mut scene = scene();
    #[rustfmt::skip]
    let mut corners = floats(&[
        -1.0,  1.0, 0.5, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0,
         1.0,  1.0, 0.5, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0,
        -1.0, -1.0, 0.5, 0.0, 0.0, 1.0, 1.0, 0.0, 1.0,
    ]);
    let mut screen = vec![0; 8 * 8 * 4];
    let screen = cells(&mut screen);
    let mut p = pipeline(&tables, &vertex, Some(&pixel), target(screen, 28, 8, 8));
    p.vertex.bound.constants = vec![cells(&mut scene)];
    p.attributes = PLAIN.to_vec();
    p.streams = vec![Stream { memory: cells(&mut corners), stride: 36, offset: 0 }];
    let mut counts = Counts::default();
    draw(&p, call(3), &mut counts);
    let at = |x: usize, y: usize| -> [u8; 4] { core::array::from_fn(|c| screen[(y * 8 + x) * 4 + c].get()) };
    // The pixels on the slanting side are not this triangle's.
    for y in 0..8 {
        for x in 0..8 {
            assert_eq!(at(x, y)[3], if x + y < 7 { 255 } else { 0 }, "{x} {y}");
        }
    }
    let part = |n: f32| (n / 16.0 * 255.0).round() as u8;
    assert_eq!(at(0, 0), [part(14.0), part(1.0), part(1.0), 255]);
    assert_eq!(at(4, 1), [part(4.0), part(9.0), part(3.0), 255]);
    assert_eq!((counts.vertices, counts.primitives, counts.pixel_runs, counts.samples), (3, 1, 28, 28));
    // Its other half, turned round, is not drawn; and is if it need not be.
    p.streams[0].stride = 36;
    let mut order = words(&[2, 1, 0]);
    p.indices = Some((cells(&mut order), 4));
    screen.iter().for_each(|c| c.set(0));
    draw(&p, call(3), &mut counts);
    assert_eq!(at(0, 0), [0; 4]);
    p.raster.cull = 1;
    draw(&p, call(3), &mut counts);
    assert_eq!(at(0, 0)[3], 255);
    p.raster.wireframe = true;
    screen.iter().for_each(|c| c.set(0));
    draw(&p, call(3), &mut counts);
    assert_eq!((at(1, 1)[3], at(2, 2)[3]), (0, 0));
    assert_eq!((at(0, 3)[3], at(3, 0)[3], at(3, 4)[3] | at(4, 4)[3]), (255, 255, 255));
}

#[test]
fn neighbours_share_no_pixel_and_leave_none_out() {
    let tables = Tables::default();
    let (vertex, pixel) = (shader!("vs_plain"), shader!("ps_colour"));
    let mut scene = scene();
    // A fan round a middle that is nowhere special; every pixel once.
    let mut corners = Vec::new();
    let ring: Vec<[f32; 2]> = (0..24).map(|n| [(n as f32 * 0.2618).cos() * 1.9, (n as f32 * 0.2618).sin() * 1.9]).collect();
    for n in 0..24 {
        for [x, y] in [[0.137, -0.291], ring[(n + 1) % 24], ring[n]] {
            corners.extend([x, y, 0.5, 1.0 / 255.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        }
    }
    let mut corners = floats(&corners);
    let mut screen = vec![0; 61 * 47 * 4];
    let screen = cells(&mut screen);
    let mut p = pipeline(&tables, &vertex, Some(&pixel), target(screen, 28, 61, 47));
    p.vertex.bound.constants = vec![cells(&mut scene)];
    p.attributes = PLAIN.to_vec();
    p.streams = vec![Stream { memory: cells(&mut corners), stride: 36, offset: 0 }];
    p.blends[0] = Blend { on: true, colour: [2, 2, 1], alpha: [2, 2, 1], mask: 15, logic: None };
    let mut counts = Counts::default();
    draw(&p, call(72), &mut counts);
    assert!(screen.iter().step_by(4).all(|c| c.get() == 1));
    assert_eq!(counts.samples, 61 * 47);
}

#[test]
fn what_is_behind_is_hidden_and_what_is_clear_is_mixed() {
    let tables = Tables::default();
    let (vertex, pixel) = (shader!("vs_all"), shader!("ps_colour"));
    let mut scene = scene();
    let mut screen = vec![0; 4 * 4 * 4];
    let screen = cells(&mut screen);
    let mut depth = vec![255; 4 * 4 * 4];
    let depth = cells(&mut depth);
    let mut p = pipeline(&tables, &vertex, Some(&pixel), target(screen, 28, 4, 4));
    p.vertex.bound.constants = vec![cells(&mut scene)];
    p.depth = Some(target(depth, 45, 4, 4));
    let mut counts = Counts::default();
    // The first of four is the nearest.
    draw(&p, Draw { count: 3, instances: 3, ..Draw::default() }, &mut counts);
    assert_eq!(screen.iter().map(Cell::get).take(4).collect::<Vec<_>>(), [255, 0, 0, 128]);
    assert_eq!(counts.samples, 16);
    // All of them, one over the other: half red, half green over it, blue.
    p.depth_stencil.comparison = 8;
    p.blends[0] = Blend { on: true, colour: [5, 6, 1], alpha: [2, 1, 1], mask: 7, logic: None };
    screen.iter().for_each(|c| c.set(0));
    draw(&p, Draw { count: 3, instances: 2, ..Draw::default() }, &mut counts);
    assert_eq!(screen.iter().map(Cell::get).take(4).collect::<Vec<_>>(), [64, 128, 0, 0]);
    // The stencil counts how often it was drawn over, in the scissors only.
    p.depth_stencil = DepthStencil { stencil: true, front: Face { fail: 1, depth_fail: 1, pass: 7, comparison: 8 }, ..DepthStencil::default() };
    p.depth_stencil.depth = false;
    p.raster.scissor = true;
    p.scissors = vec![Rectangle { left: 1, top: 1, right: 3, bottom: 2 }];
    p.pixel = None;
    draw(&p, Draw { count: 3, instances: 3, ..Draw::default() }, &mut counts);
    let stencil: Vec<u8> = depth.iter().skip(3).step_by(4).map(Cell::get).collect();
    assert_eq!(stencil, [255, 255, 255, 255, 255, 2, 2, 255, 255, 255, 255, 255, 255, 255, 255, 255]);
}

#[test]
fn several_targets_differences_and_depths() {
    let tables = Tables::default();
    let (vertex, pixel) = (shader!("vs_all"), shader!("ps_two"));
    let mut scene = scene();
    let mut one = vec![0; 8 * 8 * 16];
    let one = cells(&mut one);
    let mut two = vec![0; 8 * 8 * 16];
    let two = cells(&mut two);
    let mut depth = floats(&[0.5; 64]);
    let depth = cells(&mut depth);
    let mut p = pipeline(&tables, &vertex, Some(&pixel), target(one, 2, 8, 8));
    p.targets.push(Some(target(two, 3, 8, 8)));
    p.vertex.bound.constants = vec![cells(&mut scene)];
    p.depth = Some(target(depth, 40, 8, 8));
    draw(&p, call(3), &mut Counts::default());
    let word = |from: &[Cell<u8>], at: usize| u32::from_le_bytes(core::array::from_fn(|n| from[at * 4 + n].get()));
    let texel = |from: &[Cell<u8>], x: usize, y: usize| -> [u32; 4] { core::array::from_fn(|c| word(from, (y * 8 + x) * 4 + c)) };
    assert_eq!(texel(one, 1, 1), [0; 4]);
    assert_eq!(texel(one, 3, 5), [0; 4]);
    assert_eq!(texel(one, 3, 2).map(f32::from_bits), [3.5, 2.5, 0.125, 0.125]);
    assert_eq!(texel(two, 3, 2), [3, 1, 1.0f32.to_bits(), 7]);
    assert_eq!(f32::from_bits(word(depth, 2 * 8 + 3)), 2.5 / 8.0);
    assert_eq!(f32::from_bits(word(depth, 2 * 8 + 1)), 0.5);
}

#[test]
fn pictures_on_a_surface_that_goes_away() {
    let tables = Tables::default();
    let (vertex, pixel) = (shader!("vs_plain"), shader!("ps_picture"));
    let mut scene = floats(&[0.0; 36]);
    // The point (x, y, z) with w = z: what is twice as far is half as large.
    let mut matrix = [0.0f32; 20];
    (matrix[0], matrix[5], matrix[10], matrix[14]) = (1.0, 1.0, 0.0, 0.5);
    (matrix[10 + 1], matrix[16], matrix[17], matrix[18], matrix[19]) = (1.0, 1.0, 1.0, 1.0, 1.0);
    scene[..80].copy_from_slice(&floats(&matrix));
    #[rustfmt::skip]
    let mut corners = floats(&[
        -2.0, -1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0,
        -2.0,  2.0, 2.0, 1.0, 1.0, 1.0, 1.0, 0.0, 1.0,
         2.0, -1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.0,
         2.0,  2.0, 2.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0,
    ]);
    let mut picture: Vec<u8> = (0..16u32).flat_map(|n| [(n * 16) as u8, (n % 4 * 80) as u8, 0, 255]).collect();
    let mut screen = vec![0; 16 * 16 * 4];
    let screen = cells(&mut screen);
    let mut p = pipeline(&tables, &vertex, Some(&pixel), target(screen, 28, 16, 16));
    p.vertex.bound.constants = vec![cells(&mut scene)];
    p.attributes = PLAIN.to_vec();
    p.streams = vec![Stream { memory: cells(&mut corners), stride: 36, offset: 0 }];
    p.topology = 5;
    let bound = &mut p.pixel.as_mut().unwrap().bound;
    bound.resources = vec![View::Texture(flat(cells(&mut picture), 28, 4, 4))];
    bound.samplers = vec![Sampler { min: false, mag: false, ..Sampler::default() }];
    draw(&p, call(4), &mut Counts::default());
    // From the bottom, at 1, to the top, at 2: v = s / (2 - s), and x / w.
    for y in 0..16 {
        let s = 1.0 - (y as f32 + 0.5) / 16.0;
        let v = s / (2.0 - s);
        for x in 0..16 {
            let got = [0, 1, 2, 3].map(|c| screen[(y * 16 + x) * 4 + c].get());
            let u = ((x as f32 + 0.5) / 8.0 - 1.0) * (1.0 + v) / 4.0 + 0.5;
            let n = (v * 4.0) as u32 * 4 + (u * 4.0) as u32;
            assert_eq!(got, [(n * 16) as u8, (n % 4 * 80) as u8, 0, 255], "{x} {y}");
        }
    }
}

#[test]
fn points_become_squares() {
    let tables = Tables::default();
    let (vertex, pixel, geometry) = (shader!("vs_plain"), shader!("ps_colour"), shader!("gs_square"));
    let mut scene = scene();
    #[rustfmt::skip]
    let mut corners = floats(&[
        -0.5,  0.5, 0.5, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0,
         0.5, -0.5, 0.5, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0,
    ]);
    let mut screen = vec![0; 8 * 8 * 16];
    let screen = cells(&mut screen);
    let mut p = pipeline(&tables, &vertex, Some(&pixel), target(screen, 2, 8, 8));
    p.vertex.bound.constants = vec![cells(&mut scene)];
    p.attributes = PLAIN.to_vec();
    p.streams = vec![Stream { memory: cells(&mut corners), stride: 36, offset: 0 }];
    p.geometry = Some(Program { shader: &geometry, bound: bound(&tables) });
    p.topology = 1;
    let mut counts = Counts::default();
    draw(&p, call(2), &mut counts);
    let mut seen = [[9.0; 8]; 8];
    for (y, row) in seen.iter_mut().enumerate() {
        for (x, v) in row.iter_mut().enumerate() {
            let at = |c: usize| f32::from_le_bytes(core::array::from_fn(|n| screen[((y * 8 + x) * 4 + c) * 4 + n].get()));
            *v = at(0) + at(1) * 2.0 + at(3) * 10.0;
        }
    }
    for (y, row) in seen.iter().enumerate() {
        for (x, v) in row.iter().enumerate() {
            let wanted = match (x / 2, y / 2, x, y) {
                (_, _, 1..=2, 1..=2) => 1.0,
                (_, _, 5..=6, 5..=6) => 12.0,
                _ => 0.0,
            };
            assert_eq!(*v, wanted, "{x} {y}");
        }
    }
    assert_eq!((counts.geometry_runs, counts.geometry_primitives, counts.samples), (2, 4, 8));
    // The same to memory: three of the four triangles fit.
    let mut kept = vec![0; 3 * 3 * 12 + 8];
    let kept = cells(&mut kept);
    let at = Cell::new(0);
    p.capture = Some(Capture { entries: vec![(0, Some(0), 0, 2, 0), (0, None, 0, 1, 0)], strides: [12, 0, 0, 0], targets: [Some((kept, &at)), None, None, None], drawn: None });
    counts = Counts::default();
    draw(&p, call(2), &mut counts);
    assert_eq!((at.get(), counts.captured[0], counts.samples), (108, [3, 4], 0));
    let corner = |n: usize| [0, 1, 2].map(|c| f32::from_le_bytes(core::array::from_fn(|b| kept[n * 12 + c * 4 + b].get())));
    assert_eq!([corner(0), corner(1), corner(2), corner(6)], [[-0.75, 0.75, 0.0], [-0.25, 0.75, 0.0], [-0.75, 0.25, 0.0], [0.25, -0.25, 0.0]]);
}

#[test]
fn a_group_of_threads_waits_for_all() {
    let tables = Tables::default();
    let shader = shader!("cs_sums");
    let record = |n: u32| [n + 1, (n as f32 * 0.5).to_bits(), 0, 0];
    let mut records = words(&(0..8).flat_map(record).collect::<Vec<_>>());
    let mut raw = words(&(100..108).collect::<Vec<_>>());
    let mut texels = floats(&(0..32).map(|n| n as f32).collect::<Vec<_>>());
    let (mut a, mut b, mut c, mut d) = (vec![0; 256], vec![0; 72], vec![0; 8 * 2 * 16], vec![0; 8]);
    let (a, b, c, d) = (cells(&mut a), cells(&mut b), cells(&mut c), cells(&mut d));
    let buffer = |memory, record| View::Buffer(Buffer { memory, record, counter: None });
    let unordered = [buffer(a, 16), buffer(b, 0), View::Texture(flat(c, 2, 8, 2)), buffer(d, 4)];
    let mut line = flat(cells(&mut texels), 2, 8, 1);
    line.dimension = Dimension::Buffer;
    let bound = Bound {
        resources: vec![View::Nothing, View::Nothing, buffer(cells(&mut records), 16), buffer(cells(&mut raw), 0), View::Texture(line)],
        unordered: &unordered,
        ..bound(&tables)
    };
    dispatch(&Program { shader: &shader, bound }, [2, 1, 1]);
    let word = |from: &[Cell<u8>], at: usize| u32::from_le_bytes(core::array::from_fn(|n| from[at * 4 + n].get()));
    for group in 0..2u32 {
        let sum = 2 * (1..=4).map(|n| n + group * 4).sum::<u32>();
        for lane in 0..8u32 {
            let at = (group * 8 + lane) as usize * 4;
            let x = group * 4 + lane % 4;
            assert_eq!([0, 1, 2, 3].map(|n| word(a, at + n)), [sum, (x as f32).to_bits(), lane / 4, group * 100 + lane % 4]);
            assert_eq!(word(b, 2 + (group * 8 + lane) as usize), 100 + lane);
            assert_eq!(f32::from_bits(word(c, ((lane / 4 * 8 + x) * 4 + 2) as usize)), x as f32 * 4.0 + 2.0);
        }
    }
    assert_eq!((word(d, 0), word(d, 1)), (72, 7));
}

#[test]
fn every_way_through() {
    let tables = Tables::default();
    let (ways, mut scene) = (shader!("cs_ways"), scene());
    let mut out = vec![0; 320];
    let out = cells(&mut out);
    let unordered = [View::Nothing, View::Buffer(Buffer { memory: out, record: 0, counter: None })];
    let bound = Bound { constants: vec![cells(&mut scene)], unordered: &unordered, ..bound(&tables) };
    dispatch(&Program { shader: &ways, bound }, [1, 1, 1]);
    let word = |at: usize| u32::from_le_bytes(core::array::from_fn(|n| out[at * 4 + n].get()));
    for x in 0..16u32 {
        let mut total = 0;
        for n in 0..20 {
            if n == x {
                continue;
            }
            if n > 2 * x + 3 {
                break;
            }
            total += match n & 3 {
                0 => 1,
                1 | 2 => 10,
                _ if x & 1 == 1 => 0,
                _ => 100,
            };
        }
        let k = x & 3;
        let list = if k == 0 || k == 3 { 1.0f32 } else { 0.0 };
        assert_eq!([0, 1, 2, 3].map(|n| word(x as usize * 4 + n)), [total, ((k + x + k * x + 1) as f32).to_bits(), list.to_bits(), x], "{x}");
        assert_eq!(word(64 + x as usize), u32::from(x != 9));
    }
}

#[test]
fn what_functions_give() {
    let tables = Tables::default();
    let shader = shader!("cs_numbers");
    let none = f32::NAN;
    for (a, b) in [(1.5f32, -2.0f32), (2.5, 0.5), (-0.75, 3.0), (100.25, 7.0), (none, 1.0), (1.0, none), (0.0, 0.0), (f32::INFINITY, -1.0)] {
        let (i, j) = (a.to_bits(), b.to_bits());
        let mut raw = words(&[i, j]);
        let mut out = vec![0; 128];
        let out = cells(&mut out);
        let unordered = [View::Nothing, View::Buffer(Buffer { memory: out, record: 0, counter: None })];
        let bound = Bound {
            resources: vec![View::Nothing, View::Nothing, View::Nothing, View::Buffer(Buffer { memory: cells(&mut raw), record: 0, counter: None })],
            unordered: &unordered,
            ..bound(&tables)
        };
        dispatch(&Program { shader: &shader, bound }, [1, 1, 1]);
        let word = |at: usize| u32::from_le_bytes(core::array::from_fn(|n| out[at * 4 + n].get()));
        let floats = [
            a + b, a * b, a / b, a.sqrt(),
            a.min(b), a.max(b), if a > 0.0 { a.min(1.0) } else { 0.0 }, a - a.floor(),
            a.floor(), a.ceil(), a.trunc(), a.round_ties_even(),
            a.exp2(), a.log2(), a.sin(), a.cos(),
        ];
        for (n, wanted) in floats.into_iter().enumerate() {
            let got = f32::from_bits(word(n));
            let near = (got - wanted).abs() <= wanted.abs() * 2e-6 + 1e-6;
            assert!(near || got == wanted || got.is_nan() && wanted.is_nan(), "{}", text!("{a} {b}: {n} gives {got}, not {wanted}"));
        }
        let whole = [
            i.wrapping_mul(j), i.checked_div(j).unwrap_or(u32::MAX), i.checked_rem(j).unwrap_or(u32::MAX), i << (j & 31),
            (i as i32 >> (j & 31)) as u32, i >> (j & 31), i.count_ones(), i.checked_ilog2().unwrap_or(u32::MAX),
            if i == 0 { u32::MAX } else { i.trailing_zeros() }, i ^ !j, (i as i32).max(j as i32) as u32, i.min(j),
            a as i32 as u32, u32::from(a < b), (i as i32 as f32).to_bits(), (i as f32).to_bits(),
        ];
        assert_eq!(core::array::from_fn::<u32, 16, _>(|n| word(16 + n)), whole, "{a} {b}");
    }
}

#[test]
fn a_shadow_is_a_comparison() {
    let tables = Tables::default();
    let (vertex, pixel) = (shader!("vs_all"), shader!("ps_shadow"));
    let mut scene = scene();
    let mut depths = floats(&[0.25, 0.75, 0.75, 0.25]);
    let mut screen = vec![0; 4 * 4 * 4];
    let screen = cells(&mut screen);
    let mut p = pipeline(&tables, &vertex, Some(&pixel), target(screen, 28, 4, 4));
    p.vertex.bound.constants = vec![cells(&mut scene)];
    let bound = &mut p.pixel.as_mut().unwrap().bound;
    bound.resources = vec![View::Texture(flat(cells(&mut depths), 41, 2, 2))];
    // Lit where it is nearer than what is there.
    bound.samplers = vec![Sampler::default(), Sampler { compare: Some(2), min: false, mag: false, address: [3; 3], ..Sampler::default() }];
    draw(&p, call(3), &mut Counts::default());
    let row = |y: usize| -> [u8; 4] { core::array::from_fn(|x| screen[(y * 4 + x) * 4].get()) };
    assert_eq!([row(0), row(3)], [[0, 0, 255, 255], [255, 255, 0, 0]]);
}

#[test]
fn what_lies_behind_the_eye_is_cut_off() {
    let tables = Tables::default();
    let (vertex, pixel) = (shader!("vs_plain"), shader!("ps_colour"));
    // w = z, depth from 0.5 on; the ground, from behind the eye to far away.
    let mut matrix = [0.0f32; 20];
    (matrix[0], matrix[5], matrix[10], matrix[14], matrix[11]) = (1.0, 1.0, 1.0, -0.5, 1.0);
    matrix[16..].fill(1.0);
    let mut scene = floats(&matrix);
    #[rustfmt::skip]
    let mut corners = floats(&[
        -1000.0, -1.0, -50.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0,
            0.0, -1.0, 1e6,   1.0, 1.0, 1.0, 1.0, 0.0, 0.0,
         1000.0, -1.0, -50.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0,
    ]);
    let mut screen = vec![0; 16 * 16 * 4];
    let screen = cells(&mut screen);
    let mut p = pipeline(&tables, &vertex, Some(&pixel), target(screen, 28, 16, 16));
    p.vertex.bound.constants = vec![cells(&mut scene)];
    p.attributes = PLAIN.to_vec();
    p.streams = vec![Stream { memory: cells(&mut corners), stride: 36, offset: 0 }];
    draw(&p, call(3), &mut Counts::default());
    // The horizon is in the middle.
    for (n, texel) in screen.chunks(4).enumerate() {
        assert_eq!(texel[0].get(), if n / 16 >= 8 { 255 } else { 0 }, "{} {}", n % 16, n / 16);
    }
}
