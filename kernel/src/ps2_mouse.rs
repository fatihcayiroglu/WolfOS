//! PS/2 mouse on the i8042's auxiliary port: the packet decoder, of three
//! bytes or, for a mouse with a wheel, four (pure, host-tested) and, in the kernel, the bounded
//! controller sequence that turns the port and the mouse's reports on.
//!
//! Encodings come from the reference copies in the project's refs folder:
//! QEMU v8.2.2 `hw/input/pckbd.c` (controller commands, status and mode
//! bits), `hw/input/ps2.c` and `include/hw/input/ps2.h` (mouse commands,
//! the ACK byte, the packet and its button bits), and Linux v6.12
//! `include/linux/i8042.h` and `drivers/input/mouse/psmouse-base.c`
//! (the same bits and the motion sign rule). No code is copied.
//!
//! Packet byte 0: bit 3 always set, bits 0..3 left/right/middle, bit 4 X
//! sign, bit 5 Y sign, bits 6 and 7 X/Y overflow. Bytes 1 and 2 are the
//! low eight bits of the nine-bit motion. Y grows upwards on the wire.
//!
//! A mouse with a wheel sends that packet until it is asked with three sample
//! rates in a row (200, 100, 80); then it names itself 3 instead of 0 and adds
//! a fourth byte, the wheel's signed steps, positive towards the user.

/// Byte 0 always has this bit; a byte 0 without it is out of step.
const ALWAYS_ONE: u8 = 0x08;
const X_SIGN: u8 = 0x10;
const Y_SIGN: u8 = 0x20;
const OVERFLOW: u8 = 0xc0;
/// Left, right and middle, in that bit order.
pub const BUTTONS: u8 = 0x07;

/// One decoded report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Motion {
    /// Rightwards.
    pub dx: i32,
    /// Downwards, as on the screen.
    pub dy: i32,
    /// Bit 0 left, bit 1 right, bit 2 middle.
    pub buttons: u8,
    /// The wheel's steps, positive towards the user; 0 without one.
    pub wheel: i32,
}

/// Collects bytes into packets and resynchronises on a bad first byte.
#[derive(Clone, Copy, Debug)]
pub struct Packets {
    bytes: [u8; 4],
    /// Bytes to a packet: 4 with a wheel.
    size: usize,
    len: usize,
    dropped: u32,
    overflowed: u32,
}

impl Packets {
    pub const fn new() -> Self {
        Self { bytes: [0; 4], size: 3, len: 0, dropped: 0, overflowed: 0 }
    }

    /// As sent by a mouse with a wheel, once asked for it.
    pub const fn with_wheel() -> Self {
        Self { size: 4, ..Self::new() }
    }

    /// Bytes thrown away while looking for the start of a packet.
    pub const fn dropped(&self) -> u32 {
        self.dropped
    }

    /// Packets whose motion overflowed; their buttons still count.
    pub const fn overflowed(&self) -> u32 {
        self.overflowed
    }

    pub fn feed(&mut self, byte: u8) -> Option<Motion> {
        if self.len == 0 && byte & ALWAYS_ONE == 0 {
            self.dropped += 1;
            return None;
        }
        self.bytes[self.len] = byte;
        self.len += 1;
        if self.len < self.size {
            return None;
        }
        self.len = 0;
        let [head, x, y, z] = self.bytes;
        // The wheel has a byte of its own, which no motion spoils.
        let wheel = if self.size == 4 { i32::from(z as i8) } else { 0 };
        let buttons = head & BUTTONS;
        if head & OVERFLOW != 0 {
            // The counts wrapped: the direction is unknown, so move nowhere.
            self.overflowed += 1;
            return Some(Motion { dx: 0, dy: 0, buttons, wheel });
        }
        let nine = |low: u8, negative: bool| i32::from(low) - if negative { 256 } else { 0 };
        Some(Motion {
            dx: nine(x, head & X_SIGN != 0),
            dy: -nine(y, head & Y_SIGN != 0),
            buttons,
            wheel,
        })
    }
}

#[cfg(not(test))]
pub use controller::{enable, present};
#[cfg(protected_desktop)]
pub use controller::{mode, restore};

/// The i8042 sequence that turns the auxiliary port and the mouse on.
/// Runs once on the boot CPU with interrupts off, before any PS/2 IRQ is
/// unmasked, so no handler reads the output buffer meanwhile. Every wait
/// is bounded; any failure leaves the auxiliary port off again.
#[cfg(not(test))]
mod controller {
    use core::arch::asm;

    const DATA: u16 = 0x60;
    const STATUS: u16 = 0x64;
    const COMMAND: u16 = 0x64;

    const STATUS_OUTPUT_FULL: u8 = 0x01;
    const STATUS_INPUT_FULL: u8 = 0x02;
    const STATUS_AUX_DATA: u8 = 0x20;

    const READ_MODE: u8 = 0x20;
    const WRITE_MODE: u8 = 0x60;
    const AUX_DISABLE: u8 = 0xa7;
    const AUX_ENABLE: u8 = 0xa8;
    const KBD_DISABLE: u8 = 0xad;
    const KBD_ENABLE: u8 = 0xae;
    const WRITE_AUX: u8 = 0xd4;

    const MODE_AUX_INT: u8 = 0x02;
    const MODE_AUX_DISABLED: u8 = 0x20;

    /// Whether anything answers at the 8042's ports: a status register no
    /// device decodes reads as all ones, as on PCs without a PS/2
    /// controller. Reading the status changes nothing.
    pub fn present() -> bool {
        let status: u8;
        // SAFETY: an I/O read of the status port has no side effects.
        unsafe { asm!("in al, dx", in("dx") STATUS, out("al") status, options(nomem, nostack, preserves_flags)) };
        status != 0xff
    }

    const MOUSE_SET_DEFAULTS: u8 = 0xf6;
    const MOUSE_ENABLE_REPORTS: u8 = 0xf4;
    const MOUSE_SET_RATE: u8 = 0xf3;
    const MOUSE_ID: u8 = 0xf2;
    /// The rates that ask for the wheel, then the default again.
    const KNOCK: [u8; 3] = [200, 100, 80];
    const DEFAULT_RATE: u8 = 100;
    const WITH_WHEEL: u8 = 3;
    const ACK: u8 = 0xfa;

    /// About a few milliseconds of status reads each.
    const TRIES: u32 = 200_000;

    fn inb(port: u16) -> u8 {
        let value: u8;
        // SAFETY: the i8042 status and data ports; reads have no side
        // effect beyond taking the output byte, which this sequence owns.
        unsafe { asm!("in al, dx", in("dx") port, out("al") value, options(nomem, nostack, preserves_flags)) };
        value
    }

    fn outb(port: u16, value: u8) {
        // SAFETY: the i8042 command and data ports, with the commands above.
        unsafe { asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack, preserves_flags)) };
    }

    fn writable() -> Result<(), &'static str> {
        for _ in 0..TRIES {
            if inb(STATUS) & STATUS_INPUT_FULL == 0 {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err("input_full")
    }

    fn command(byte: u8) -> Result<(), &'static str> {
        writable()?;
        outb(COMMAND, byte);
        Ok(())
    }

    fn data(byte: u8) -> Result<(), &'static str> {
        writable()?;
        outb(DATA, byte);
        Ok(())
    }

    /// The next output byte from the side asked for; a byte from the other
    /// side is the keyboard's, held while its port was off, and stays lost.
    fn read(aux: bool) -> Result<u8, &'static str> {
        for _ in 0..TRIES {
            let status = inb(STATUS);
            if status & STATUS_OUTPUT_FULL != 0 {
                let byte = inb(DATA);
                if (status & STATUS_AUX_DATA != 0) == aux {
                    return Ok(byte);
                }
            }
            core::hint::spin_loop();
        }
        Err(if aux { "no_mouse_reply" } else { "no_mode" })
    }

    fn to_mouse(byte: u8) -> Result<(), &'static str> {
        command(WRITE_AUX)?;
        data(byte)?;
        match read(true)? {
            ACK => Ok(()),
            _ => Err("mouse_refused"),
        }
    }

    fn rate(per_second: u8) -> Result<(), &'static str> {
        to_mouse(MOUSE_SET_RATE)?;
        to_mouse(per_second)
    }

    /// Ask for the wheel; whether the mouse has one.
    fn wheel() -> Result<bool, &'static str> {
        for per_second in KNOCK {
            rate(per_second)?;
        }
        to_mouse(MOUSE_ID)?;
        let id = read(true)?;
        rate(DEFAULT_RATE)?;
        Ok(id == WITH_WHEEL)
    }

    /// Turn the auxiliary port and the mouse's reports on, with its IRQ
    /// enabled in the controller's mode byte; whether it has a wheel.
    /// Keyboard input is held off meanwhile and turned back on before
    /// returning, either way.
    pub fn enable() -> Result<bool, &'static str> {
        command(KBD_DISABLE)?;
        // Anything already waiting belongs to no one now.
        for _ in 0..16 {
            if inb(STATUS) & STATUS_OUTPUT_FULL == 0 {
                break;
            }
            let _ = inb(DATA);
        }
        let result = (|| {
            command(READ_MODE)?;
            let mode = read(false)?;
            command(AUX_ENABLE)?;
            let result = (|| {
                to_mouse(MOUSE_SET_DEFAULTS)?;
                let wheel = wheel()?;
                to_mouse(MOUSE_ENABLE_REPORTS)?;
                command(WRITE_MODE)?;
                data((mode | MODE_AUX_INT) & !MODE_AUX_DISABLED)?;
                Ok(wheel)
            })();
            if result.is_err() {
                // Leave the port as it was found: off, its IRQ off.
                let _ = command(AUX_DISABLE);
                let _ = command(WRITE_MODE).and_then(|()| data((mode & !MODE_AUX_INT) | MODE_AUX_DISABLED));
            }
            result
        })();
        command(KBD_ENABLE)?;
        result
    }

    /// The controller's mode: which ports interrupt, and that the keyboard's
    /// codes are translated. Interrupts are off, and the port is idle.
    #[cfg(protected_desktop)]
    pub fn mode() -> Result<u8, &'static str> {
        command(READ_MODE)?;
        read(false)
    }

    /// Give the controller, which a sleep reset, the mode it had, and have the
    /// keyboard send again.
    #[cfg(protected_desktop)]
    pub fn restore(mode: u8) -> Result<(), &'static str> {
        const SCAN: u8 = 0xf4;
        command(KBD_DISABLE)?;
        for _ in 0..16 {
            if inb(STATUS) & STATUS_OUTPUT_FULL == 0 {
                break;
            }
            let _ = inb(DATA);
        }
        command(WRITE_MODE)?;
        data(mode)?;
        command(KBD_ENABLE)?;
        data(SCAN)?;
        if read(false)? == ACK { Ok(()) } else { Err("no_keyboard_answer") }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(p: &mut Packets, bytes: [u8; 3]) -> Option<Motion> {
        assert_eq!(p.feed(bytes[0]), None);
        assert_eq!(p.feed(bytes[1]), None);
        p.feed(bytes[2])
    }

    #[test]
    fn motion_signs_follow_the_screen() {
        let mut p = Packets::new();
        // Right 5, up 3 on the wire: down -3 on screen.
        assert_eq!(packet(&mut p, [0x08, 5, 3]), Some(Motion { dx: 5, dy: -3, buttons: 0, wheel: 0 }));
        // Left 1, down 2 on the wire.
        assert_eq!(packet(&mut p, [0x08 | 0x10 | 0x20, 0xff, 0xfe]), Some(Motion { dx: -1, dy: 2, buttons: 0, wheel: 0 }));
        // The extremes of nine bits.
        assert_eq!(packet(&mut p, [0x08 | 0x10, 0x00, 0xff]), Some(Motion { dx: -256, dy: -255, buttons: 0, wheel: 0 }));
        assert_eq!(packet(&mut p, [0x08 | 0x20, 0x7f, 0x00]), Some(Motion { dx: 127, dy: 256, buttons: 0, wheel: 0 }));
    }

    #[test]
    fn the_three_buttons_and_nothing_else() {
        let mut p = Packets::new();
        for buttons in 0..8u8 {
            let m = packet(&mut p, [0x08 | buttons, 0, 0]).unwrap();
            assert_eq!(m, Motion { dx: 0, dy: 0, buttons, wheel: 0 });
        }
    }

    #[test]
    fn a_first_byte_without_bit_3_is_skipped_until_one_has_it() {
        let mut p = Packets::new();
        assert_eq!(p.feed(0x00), None);
        assert_eq!(p.feed(0x05), None);
        assert_eq!(p.dropped(), 2);
        assert_eq!(packet(&mut p, [0x09, 2, 0]), Some(Motion { dx: 2, dy: 0, buttons: 1, wheel: 0 }));
        // Bit 3 in byte 1 or 2 is just motion.
        assert_eq!(packet(&mut p, [0x08, 0x08, 0x08]), Some(Motion { dx: 8, dy: -8, buttons: 0, wheel: 0 }));
        assert_eq!(p.dropped(), 2);
    }

    #[test]
    fn a_wheel_is_a_fourth_byte() {
        let mut p = Packets::with_wheel();
        for (z, wheel) in [(0, 0), (1, 1), (0xff, -1), (0x7f, 127), (0x81, -127)] {
            assert_eq!(packet(&mut p, [0x09, 5, 3]), None);
            assert_eq!(p.feed(z), Some(Motion { dx: 5, dy: -3, buttons: 1, wheel }));
        }
        // A motion too large to count loses no step, and the fourth byte is
        // never taken for a first one.
        assert_eq!(packet(&mut p, [0x48, 5, 3]), None);
        assert_eq!(p.feed(0x08), Some(Motion { dx: 0, dy: 0, buttons: 0, wheel: 8 }));
        assert_eq!((p.dropped(), p.overflowed()), (0, 1));
    }

    #[test]
    fn overflow_keeps_the_buttons_and_moves_nowhere() {
        let mut p = Packets::new();
        assert_eq!(packet(&mut p, [0x08 | 0x40 | 0x01, 0x12, 0x34]), Some(Motion { dx: 0, dy: 0, buttons: 1, wheel: 0 }));
        assert_eq!(packet(&mut p, [0x08 | 0x80 | 0x02, 0x12, 0x34]), Some(Motion { dx: 0, dy: 0, buttons: 2, wheel: 0 }));
        assert_eq!(p.overflowed(), 2);
    }

    #[test]
    fn matches_qemu_packets_for_the_hmp_moves_the_smoke_sends() {
        // QEMU's ps2_mouse_send_packet: head 0x08 | sign bits | buttons,
        // then dx & 0xff and dy & 0xff with dy = -(screen motion).
        let wire = |dx: i32, dy_screen: i32, buttons: u8| {
            let dy = -dy_screen;
            [0x08 | (u8::from(dx < 0) << 4) | (u8::from(dy < 0) << 5) | buttons, dx as u8, dy as u8]
        };
        let mut p = Packets::new();
        for (dx, dy, b) in [(40, 30, 0), (-127, 127, 1), (0, -64, 4), (127, -127, 3)] {
            assert_eq!(packet(&mut p, wire(dx, dy, b)), Some(Motion { dx, dy, buttons: b, wheel: 0 }));
        }
    }

    #[test]
    fn a_mouse_with_a_wheel_sends_a_fourth_byte() {
        let mut p = Packets::with_wheel();
        for (byte, wheel) in [(1u8, 1), (0xff, -1), (0, 0), (0x80, -128)] {
            assert_eq!(packet(&mut p, [0x08 | 0x10, 0xfe, 0]), None);
            assert_eq!(p.feed(byte), Some(Motion { dx: -2, dy: 0, buttons: 0, wheel }));
        }
        // Its turns count even where the motion overflowed.
        assert_eq!(packet(&mut p, [0x08 | 0x40, 9, 9]), None);
        assert_eq!(p.feed(2), Some(Motion { dx: 0, dy: 0, buttons: 0, wheel: 2 }));
        // The next first byte is looked at as one.
        assert_eq!((p.feed(0x01), p.dropped()), (None, 1));
    }
}
