//! WolfOS desktop application "cube" (ADR-0359), in Rust: a textured cube
//! turning in a window of its own, drawn by WolfGFX's 3D commands.
//!
//! The cube's six faces are twelve TRIANGLE3D commands through a rotation
//! MATRIX and a VIEW, with the depth buffer on, shaded by a WolfIR
//! program compiled with WolfShader: a checkered texture lit by each
//! face's brightness, mixed correctly for perspective. Space pauses, Q or the close button quits; it prints
//! how many frames it drew and exits 0.
#![no_std]
#![no_main]

#[macro_use]
extern crate wolfos;

use wolfos::{Gfx, Window, EV_CLOSE, EV_KEY};

/// sin(2 pi i / 64), 16.16 fixed point.
const SIN: [i32; 64] = [
    0, 6424, 12785, 19024, 25080, 30893, 36410, 41576, 46341, 50660, 54491, 57798, 60547, 62714, 64277, 65220,
    65536, 65220, 64277, 62714, 60547, 57798, 54491, 50660, 46341, 41576, 36410, 30893, 25080, 19024, 12785, 6424,
    0, -6424, -12785, -19024, -25080, -30893, -36410, -41576, -46341, -50660, -54491, -57798, -60547, -62714,
    -64277, -65220, -65536, -65220, -64277, -62714, -60547, -57798, -54491, -50660, -46341, -41576, -36410, -30893,
    -25080, -19024, -12785, -6424,
];

const SHADER: &str = "\
    r0 = in u\n r1 = in v\n r2 = tex 0 r0\n r4 = in r   # the face's brightness\n\
    r3 = chan r2 r\n r3 = mul r3 r4\n r5 = chan r2 g\n r5 = mul r5 r4\n\
    r6 = chan r2 b\n r6 = mul r6 r4\n out r3 r5 r6\n";

const HALF: i16 = 60;
/// A face: its four corners as -1 or +1 on each axis, and its brightness.
const FACES: [([[i16; 3]; 4], u32); 6] = [
    ([[-1, -1, 1], [1, -1, 1], [1, 1, 1], [-1, 1, 1]], 0xff),
    ([[1, -1, -1], [-1, -1, -1], [-1, 1, -1], [1, 1, -1]], 0x90),
    ([[1, -1, 1], [1, -1, -1], [1, 1, -1], [1, 1, 1]], 0xd0),
    ([[-1, -1, -1], [-1, -1, 1], [-1, 1, 1], [-1, 1, -1]], 0xb0),
    ([[-1, 1, 1], [1, 1, 1], [1, 1, -1], [-1, 1, -1]], 0xe8),
    ([[-1, -1, -1], [1, -1, -1], [1, -1, 1], [-1, -1, 1]], 0x78),
];

/// The list, kept off the program's one-page stack.
static mut LIST: Gfx = Gfx::new();

fn mul(a: i32, b: i32) -> i32 {
    ((a as i64 * b as i64) >> 16) as i32
}

/// Turned `a` about y and `b` about x, 220 units in front of the eye.
fn matrix(a: usize, b: usize) -> [i32; 12] {
    let (s1, c1) = (SIN[a % 64], SIN[(a + 16) % 64]);
    let (s2, c2) = (SIN[b % 64], SIN[(b + 16) % 64]);
    [c1, mul(s1, s2), mul(s1, c2), 0, 0, c2, -s2, 0, -s1, mul(c1, s2), mul(c1, c2), 220 << 16]
}

fn frame(list: &mut Gfx, program: &[u8], turn: usize) {
    let mut checks = [0u32; 16];
    for (i, texel) in checks.iter_mut().enumerate() {
        *texel = if (i / 4 + i % 4) % 2 == 0 { 0xff4a_90d9 } else { 0xffe8_e8f0 };
    }
    list.reset().clear(0x0016_1a24).depth(true).texture(0, 4, 4, &checks).shader(program);
    // The checks keep their shape in perspective, and a face that reaches
    // past the eye would be cut, not lost (ADR-0380).
    list.raster(wolfos::RASTER_CLIP | wolfos::RASTER_PERSPECTIVE);
    list.matrix(matrix(turn, turn / 2 + 8)).view(120, 104, 150);
    for (corners, light) in FACES {
        let colour = light << 16 | light << 8 | light;
        let at = |i: usize| (corners[i][0] * HALF, corners[i][1] * HALF, corners[i][2] * HALF);
        let uv = [(0u8, 0u8), (255, 0), (255, 255), (0, 255)];
        for tri in [[0, 1, 2], [0, 2, 3]] {
            list.triangle(true, tri.map(|i| {
                let (x, y, z) = at(i);
                (x, y, z, colour, uv[i].0, uv[i].1)
            }));
        }
    }
}

fn main(_args: wolfos::Args) -> i32 {
    let Ok(program) = wolfos::shader::compile(SHADER) else { return 2 };
    let Ok(window) = Window::new(240, 208, "Cube") else { return 3 };
    // SAFETY: the program has one thread; nothing else refers to LIST.
    let list = unsafe { &mut *(&raw mut LIST) };
    let (mut turn, mut drawn, mut paused) = (0usize, 0u32, false);
    loop {
        if !paused || drawn == 0 {
            frame(list, program.as_bytes(), turn);
            match window.draw(list) {
                Ok(_) => drawn += 1,
                Err(_) => return 4,
            }
            turn += 1;
        }
        match window.event(5) {
            Ok(Some(e)) if e.kind == EV_CLOSE => break,
            Ok(Some(e)) if e.kind == EV_KEY && e.down && e.text_len == 1 => match e.text[0] | 0x20 {
                b'q' => break,
                b' ' => paused = !paused,
                _ => {}
            },
            Ok(_) => {}
            Err(_) => return 5,
        }
    }
    println!("cube drew {} frames", drawn);
    0
}

entry!(main);
