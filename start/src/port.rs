//! Port I/O: the serial log and PCI's configuration ports.
use core::arch::asm;
use core::fmt;

const COM1: u16 = 0x3f8;

fn out8(port: u16, value: u8) {
    // SAFETY: only COM1's registers, at CPL0.
    unsafe { asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack, preserves_flags)) };
}

fn in8(port: u16) -> u8 {
    let value;
    // SAFETY: as for `out8`.
    unsafe { asm!("in al, dx", in("dx") port, out("al") value, options(nomem, nostack, preserves_flags)) };
    value
}

/// 115200 baud, 8 bits, no parity, no interrupts: as the kernel sets it.
pub fn serial_init() {
    for (register, value) in [(1, 0x00), (3, 0x80), (0, 0x01), (1, 0x00), (3, 0x03), (2, 0xc7), (4, 0x0b)] {
        out8(COM1 + register, value);
    }
}

pub struct Serial;

impl fmt::Write for Serial {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for byte in text.bytes() {
            // Bounded: there may be no port.
            for _ in 0..100_000 {
                if in8(COM1 + 5) & 0x20 != 0 {
                    out8(COM1, byte);
                    break;
                }
                core::hint::spin_loop();
            }
        }
        Ok(())
    }
}

/// A word of a function's configuration space, through ports 0xCF8/0xCFC.
fn config(bus: u32, device: u32, function: u32, offset: u32) -> u32 {
    let address = 1 << 31 | bus << 16 | device << 11 | function << 8 | offset;
    let value;
    // SAFETY: PCI configuration mechanism 1, only read, on the only CPU
    // that runs.
    unsafe {
        asm!("out dx, eax", in("dx") 0xcf8u16, in("eax") address, options(nomem, nostack, preserves_flags));
        asm!("in eax, dx", in("dx") 0xcfcu16, out("eax") value, options(nomem, nostack, preserves_flags));
    }
    value
}

/// Whether any PCI function has this class, given as class, subclass and
/// programming interface.
pub fn any_function(is: impl Fn(u8, u8, u8) -> bool) -> bool {
    (0..256).any(|bus| {
        (0..32).any(|device| {
            if config(bus, device, 0, 0) as u16 == 0xffff {
                return false;
            }
            let functions = if config(bus, device, 0, 12) >> 16 & 0x80 != 0 { 8 } else { 1 };
            (0..functions).any(|function| {
                let [_, interface, subclass, class] = config(bus, device, function, 8).to_le_bytes();
                config(bus, device, function, 0) as u16 != 0xffff && is(class, subclass, interface)
            })
        })
    })
}

pub fn halt() -> ! {
    loop {
        // SAFETY: nothing is left to do; interrupts are off already.
        unsafe { asm!("cli", "hlt", options(nomem, nostack)) };
    }
}
