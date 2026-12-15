//! QEMU-only proof that the WolfDisplay reference compositor, running in
//! the kernel, composes its fixed desktop straight into scanout memory and
//! that both checkpoints (a full repaint, then a damage-only repaint after
//! a move and a raise) read back exactly as the host tests publish. CPU
//! rendering only. The framebuffer region it uses is restored.

use crate::{
    compositor::scene,
    gfx_raster::{Surface, scene::Fnv},
    serial,
};

const WIDTH: u64 = 1280;
const HEIGHT: u64 = 800;
const PITCH: u64 = 5120;
const ROW: usize = (PITCH / 4) as usize;
const X0: usize = 480;
const Y0: usize = 300;
const AREA: usize = (scene::WIDTH * scene::HEIGHT) as usize;

struct Buffers {
    images: [u32; scene::IMAGE_PIXELS],
    saved: [u32; AREA],
}

static mut BUFFERS: Buffers = Buffers {
    images: [0; scene::IMAGE_PIXELS],
    saved: [0; AREA],
};

fn at(row: usize, col: usize) -> usize {
    (Y0 + row) * ROW + X0 + col
}

/// FNV-1a of the region as scanout memory holds it. `region` points at the
/// region's first pixel and rows are `ROW` pixels apart.
fn shown(region: *const u32) -> u64 {
    scene::fnv(|y, hash: &mut Fnv| {
        for col in 0..scene::WIDTH as usize {
            // SAFETY: inside the checked region, see `prove`.
            let pixel = unsafe { region.add(y as usize * ROW + col).read_volatile() };
            hash.bytes(&pixel.to_le_bytes());
        }
    })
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
        serial::write_line("WOLFOS_COMPOSITOR_FAIL stage=layout");
        return false;
    }
    // SAFETY: single vCPU, called once during boot; no other reference to
    // BUFFERS exists.
    let buffers = unsafe { &mut *(&raw mut BUFFERS) };
    let pixels = pointer.cast::<u32>();
    let rows = scene::HEIGHT as usize;
    let cols = scene::WIDTH as usize;

    // SAFETY (every access to `pixels` here and in `shown`): the region
    // 480..800 x 300..500 lies inside the checked 1280x800 framebuffer with
    // a 5120-byte pitch, and the pointer is 4-byte aligned.
    for row in 0..rows {
        for col in 0..cols {
            buffers.saved[row * cols + col] = unsafe { pixels.add(at(row, col)).read_volatile() };
        }
    }
    if scene::paint(&mut buffers.images).is_err() {
        serial::write_line("WOLFOS_COMPOSITOR_FAIL stage=paint");
        return false;
    }
    // The compositor writes scanout memory directly, through a slice that
    // starts at the region's first pixel and keeps the framebuffer pitch.
    let len = ROW * (rows - 1) + cols;
    let region = unsafe { core::slice::from_raw_parts_mut(pixels.add(at(0, 0)), len) };
    let mut target = Surface {
        width: scene::WIDTH,
        height: scene::HEIGHT,
        pitch: ROW as u32,
        color: region,
        depth: None,
    };

    let result = (|| {
        let mut compositor = scene::build(&buffers.images)?;
        let first = compositor
            .compose(&mut target)?
            .ok_or(crate::compositor::Error::WrongTarget)?;
        // Read through the slice the compositor writes, not a second path.
        let first_fnv = shown(target.color.as_ptr());
        scene::step(&mut compositor)?;
        let second = compositor
            .compose(&mut target)?
            .ok_or(crate::compositor::Error::WrongTarget)?;
        let second_fnv = shown(target.color.as_ptr());
        Ok::<_, crate::compositor::Error>((first, first_fnv, second, second_fnv))
    })();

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

    let (first, first_fnv, second, second_fnv) = match result {
        Ok(values) => values,
        Err(error) => {
            serial::write_fmt(format_args!(
                "WOLFOS_COMPOSITOR_FAIL stage=compose error={:?} restored={}\n",
                error,
                u8::from(restored)
            ));
            return false;
        }
    };
    let area = second.area;
    let matches = first_fnv == scene::FIRST_FNV
        && first.pixels_written == scene::FIRST_WRITTEN
        && second_fnv == scene::SECOND_FNV
        && second.pixels_written == scene::SECOND_WRITTEN
        && second.windows_drawn as u64 == scene::SECOND_DRAWN
        && second.windows_skipped as u64 == scene::SECOND_SKIPPED
        && [area.x, area.y, area.width, area.height].map(u64::from)
            == [
                scene::SECOND_X,
                scene::SECOND_Y,
                scene::SECOND_W,
                scene::SECOND_H,
            ];
    serial::write_fmt(format_args!(
        "{} size={}x{} at={},{} windows={} first_written={} first_fnv={:#018x} second_area={},{},{}x{} second_drawn={} second_skipped={} second_written={} second_fnv={:#018x} match={} restored={} native_accel=0\n",
        if matches && restored {
            "WOLFOS_COMPOSITOR_OK"
        } else {
            "WOLFOS_COMPOSITOR_FAIL stage=compare"
        },
        scene::WIDTH,
        scene::HEIGHT,
        X0,
        Y0,
        scene::WINDOWS.len(),
        first.pixels_written,
        first_fnv,
        area.x,
        area.y,
        area.width,
        area.height,
        second.windows_drawn,
        second.windows_skipped,
        second.pixels_written,
        second_fnv,
        u8::from(matches),
        u8::from(restored),
    ));
    matches && restored
}
