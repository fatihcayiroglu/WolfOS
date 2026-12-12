//! QEMU-only proof that the WolfGFX software reference rasterizer produces,
//! inside the kernel, the exact image its host tests publish, and that the
//! image reaches scanout memory byte for byte. CPU rendering only: no GPU
//! command submission, no DMA. The framebuffer region it uses is restored.

use crate::{
    gfx_raster::scene::{self, Fnv},
    serial,
};

const WIDTH: u64 = 1280;
const HEIGHT: u64 = 800;
const PITCH: u64 = 5120;
/// Top-left pixel of the region the scene is shown in.
const X0: usize = 512;
const Y0: usize = 320;

struct Buffers {
    color: [u32; scene::PIXELS],
    depth: [u16; scene::PIXELS],
    saved: [u32; scene::PIXELS],
}

static mut BUFFERS: Buffers = Buffers {
    color: [0; scene::PIXELS],
    depth: [0; scene::PIXELS],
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
        serial::write_line("WOLFOS_GFX_RASTER_FAIL stage=layout");
        return false;
    }
    // SAFETY: single vCPU, called once during boot before any other user of
    // these buffers; no other reference to BUFFERS exists.
    let buffers = unsafe { &mut *(&raw mut BUFFERS) };
    let pixels = pointer.cast::<u32>();

    let stats = match scene::render(&mut buffers.color, &mut buffers.depth) {
        Ok(stats) => stats,
        Err(error) => {
            serial::write_fmt(format_args!(
                "WOLFOS_GFX_RASTER_FAIL stage=render error={:?}\n",
                error
            ));
            return false;
        }
    };
    let color_fnv = scene::color_fnv(&buffers.color);
    let depth_fnv = scene::depth_fnv(&buffers.depth);

    let rows = scene::HEIGHT as usize;
    let cols = scene::WIDTH as usize;
    // SAFETY (all volatile accesses below): the region 512..768 x 320..480
    // lies inside the checked 1280x800 framebuffer with a 5120-byte pitch,
    // and the pointer is 4-byte aligned.
    for row in 0..rows {
        for col in 0..cols {
            buffers.saved[row * cols + col] = unsafe { pixels.add(at(row, col)).read_volatile() };
        }
    }
    for row in 0..rows {
        for col in 0..cols {
            unsafe {
                pixels
                    .add(at(row, col))
                    .write_volatile(buffers.color[row * cols + col])
            };
        }
    }
    let mut shown = Fnv::new();
    for row in 0..rows {
        for col in 0..cols {
            let pixel = unsafe { pixels.add(at(row, col)).read_volatile() };
            shown.bytes(&pixel.to_le_bytes());
        }
    }
    for row in 0..rows {
        for col in 0..cols {
            unsafe {
                pixels
                    .add(at(row, col))
                    .write_volatile(buffers.saved[row * cols + col])
            };
        }
    }
    let restored = (0..rows).all(|row| {
        (0..cols).all(|col| {
            let pixel = unsafe { pixels.add(at(row, col)).read_volatile() };
            pixel == buffers.saved[row * cols + col]
        })
    });

    let matches = stats.covered == scene::COVERED
        && stats.written == scene::WRITTEN
        && color_fnv == scene::COLOR_FNV
        && depth_fnv == scene::DEPTH_FNV
        && shown.0 == scene::COLOR_FNV;
    serial::write_fmt(format_args!(
        "{} size={}x{} at={},{} covered={} written={} color_fnv={:#018x} depth_fnv={:#018x} scanout_fnv={:#018x} match={} restored={} native_accel=0\n",
        if matches && restored {
            "WOLFOS_GFX_RASTER_OK"
        } else {
            "WOLFOS_GFX_RASTER_FAIL stage=compare"
        },
        scene::WIDTH,
        scene::HEIGHT,
        X0,
        Y0,
        stats.covered,
        stats.written,
        color_fnv,
        depth_fnv,
        shown.0,
        u8::from(matches),
        u8::from(restored),
    ));
    matches && restored
}
