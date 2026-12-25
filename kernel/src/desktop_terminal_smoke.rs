//! QEMU-only proof that the desktop and its terminal work together inside
//! the kernel: a panel and a terminal window, a click to the panel and
//! back, then a line typed on the Turkish Q layout into a program that
//! echoes it and answers. Every step is repainted by damage only. The
//! final desktop must match the host-published checksum, agree with a full
//! repaint, and reach scanout memory byte for byte. The key events are the
//! scripted session's (USB HID usages), not a live keyboard. CPU rendering
//! only: no GPU command submission, no DMA. The framebuffer region it uses
//! is restored.

use crate::{serial, terminal_window::scene};

const WIDTH: u64 = 1280;
const HEIGHT: u64 = 800;
const PITCH: u64 = 5120;
/// Top-left pixel of the region the desktop is shown in.
const X0: usize = 640;
const Y0: usize = 96;
const ROWS: usize = scene::HEIGHT as usize;
const COLS: usize = scene::WIDTH as usize;

struct Buffers {
    screen: [u32; scene::SCREEN_PIXELS],
    saved: [u32; scene::SCREEN_PIXELS],
    panel: [u32; scene::PANEL_PIXELS],
    terminal: [u32; scene::TERMINAL_PIXELS],
}

static mut BUFFERS: Buffers = Buffers {
    screen: [0; scene::SCREEN_PIXELS],
    saved: [0; scene::SCREEN_PIXELS],
    panel: [0; scene::PANEL_PIXELS],
    terminal: [0; scene::TERMINAL_PIXELS],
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
        serial::write_line("WOLFOS_DESKTOP_TERMINAL_FAIL stage=layout");
        return false;
    }
    // SAFETY: single vCPU, called once during boot before any other user of
    // these buffers; no other reference to BUFFERS exists.
    let buffers = unsafe { &mut *(&raw mut BUFFERS) };
    let framebuffer = pointer.cast::<u32>();

    let played = match scene::play(
        &mut buffers.screen,
        &mut buffers.panel,
        &mut buffers.terminal,
    ) {
        Ok(played) => played,
        Err(error) => {
            let (layer, cause) = error.cause();
            serial::write_fmt(format_args!(
                "WOLFOS_DESKTOP_TERMINAL_FAIL stage=play layer={} error={:?}\n",
                layer, cause
            ));
            return false;
        }
    };

    // SAFETY (all volatile accesses below): the region 640..960 x 96..296
    // lies inside the checked 1280x800 framebuffer with a 5120-byte pitch,
    // and the pointer is 4-byte aligned.
    for row in 0..ROWS {
        for col in 0..COLS {
            buffers.saved[row * COLS + col] =
                unsafe { framebuffer.add(at(row, col)).read_volatile() };
        }
    }
    for row in 0..ROWS {
        for col in 0..COLS {
            unsafe {
                framebuffer
                    .add(at(row, col))
                    .write_volatile(buffers.screen[row * COLS + col])
            };
        }
    }
    let mut shown = [0u8; 4];
    let mut hash = scene::bytes_fnv(&[]);
    for row in 0..ROWS {
        for col in 0..COLS {
            let pixel = unsafe { framebuffer.add(at(row, col)).read_volatile() };
            shown.copy_from_slice(&pixel.to_le_bytes());
            for byte in shown {
                hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
    }
    for row in 0..ROWS {
        for col in 0..COLS {
            unsafe {
                framebuffer
                    .add(at(row, col))
                    .write_volatile(buffers.saved[row * COLS + col])
            };
        }
    }
    let restored = (0..ROWS).all(|row| {
        (0..COLS).all(|col| {
            let pixel = unsafe { framebuffer.add(at(row, col)).read_volatile() };
            pixel == buffers.saved[row * COLS + col]
        })
    });

    let matches = played.read_len as usize == scene::READ.len()
        && played.read_fnv == scene::bytes_fnv(scene::READ)
        && played.repaints == scene::REPAINTS
        && played.written == scene::WRITTEN
        && played.fnv == scene::FNV
        && played.full_fnv == scene::FNV
        && hash == scene::FNV;
    serial::write_fmt(format_args!(
        "{} screen={}x{} at={},{} layout=tr-q read={} read_fnv={:#018x} repaints={} written={} image_fnv={:#018x} full_fnv={:#018x} scanout_fnv={:#018x} match={} restored={} native_accel=0\n",
        if matches && restored {
            "WOLFOS_DESKTOP_TERMINAL_OK"
        } else {
            "WOLFOS_DESKTOP_TERMINAL_FAIL stage=compare"
        },
        scene::WIDTH,
        scene::HEIGHT,
        X0,
        Y0,
        played.read_len,
        played.read_fnv,
        played.repaints,
        played.written,
        played.fnv,
        played.full_fnv,
        hash,
        u8::from(matches),
        u8::from(restored),
    ));
    matches && restored
}
