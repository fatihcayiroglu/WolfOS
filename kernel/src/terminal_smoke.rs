//! QEMU-only proof that the WolfTerminal renderer draws, inside the kernel,
//! the exact image its host tests publish for a fixed session, frame by
//! frame, and that the image reaches scanout memory byte for byte. CPU
//! rendering only: no GPU command submission, no DMA. The framebuffer
//! region it uses is restored.

use crate::{
    serial,
    terminal_render::scene::{self, Fnv},
};

const WIDTH: u64 = 1280;
const HEIGHT: u64 = 800;
const PITCH: u64 = 5120;
/// Top-left pixel of the region the terminal is shown in.
const X0: usize = 992;
const Y0: usize = 640;

struct Buffers {
    pixels: [u32; scene::PIXELS],
    saved: [u32; scene::PIXELS],
}

static mut BUFFERS: Buffers = Buffers {
    pixels: [0; scene::PIXELS],
    saved: [0; scene::PIXELS],
};

fn at(row: usize, col: usize) -> usize {
    (Y0 + row) * (PITCH as usize / 4) + X0 + col
}

pub(crate) fn prove(width: u64, height: u64, pitch: u64, pointer: *mut u8) -> bool {
    // The caller already matched the Limine framebuffer against the attested
    // Bochs VBE 1280x800x32 mode.
    if width != WIDTH
        || height != HEIGHT
        || pitch != PITCH
        || pointer.is_null()
        || (pointer as usize) % 4 != 0
    {
        serial::write_line("WOLFOS_TERMINAL_FAIL stage=layout");
        return false;
    }
    // SAFETY: single vCPU, called once during boot before any other user of
    // these buffers; no other reference to BUFFERS exists.
    let buffers = unsafe { &mut *(&raw mut BUFFERS) };
    let framebuffer = pointer.cast::<u32>();

    let (frames, cells) = match scene::render(&mut buffers.pixels) {
        Ok(counts) => counts,
        Err(error) => {
            serial::write_fmt(format_args!(
                "WOLFOS_TERMINAL_FAIL stage=render error={:?}\n",
                error
            ));
            return false;
        }
    };
    let image_fnv = scene::fnv(&buffers.pixels);

    let (rows, cols) = (scene::HEIGHT, scene::WIDTH);
    // SAFETY (all volatile accesses below): the region 992..1232 x 640..760
    // lies inside the checked 1280x800 framebuffer with a 5120-byte pitch,
    // and the pointer is 4-byte aligned.
    for row in 0..rows {
        for col in 0..cols {
            buffers.saved[row * cols + col] =
                unsafe { framebuffer.add(at(row, col)).read_volatile() };
        }
    }
    for row in 0..rows {
        for col in 0..cols {
            unsafe {
                framebuffer
                    .add(at(row, col))
                    .write_volatile(buffers.pixels[row * cols + col])
            };
        }
    }
    let mut shown = Fnv::new();
    for row in 0..rows {
        for col in 0..cols {
            let pixel = unsafe { framebuffer.add(at(row, col)).read_volatile() };
            shown.pixels(&[pixel]);
        }
    }
    for row in 0..rows {
        for col in 0..cols {
            unsafe {
                framebuffer
                    .add(at(row, col))
                    .write_volatile(buffers.saved[row * cols + col])
            };
        }
    }
    let restored = (0..rows).all(|row| {
        (0..cols).all(|col| {
            let pixel = unsafe { framebuffer.add(at(row, col)).read_volatile() };
            pixel == buffers.saved[row * cols + col]
        })
    });

    let matches = frames == scene::FRAMES
        && cells == scene::CELLS
        && image_fnv == scene::FNV
        && shown.0 == scene::FNV;
    serial::write_fmt(format_args!(
        "{} grid={}x{} size={}x{} at={},{} frames={} cells={} image_fnv={:#018x} scanout_fnv={:#018x} match={} restored={} native_accel=0\n",
        if matches && restored {
            "WOLFOS_TERMINAL_OK"
        } else {
            "WOLFOS_TERMINAL_FAIL stage=compare"
        },
        scene::COLS,
        scene::ROWS,
        scene::WIDTH,
        scene::HEIGHT,
        X0,
        Y0,
        frames,
        cells,
        image_fnv,
        shown.0,
        u8::from(matches),
        u8::from(restored),
    ));
    matches && restored
}
