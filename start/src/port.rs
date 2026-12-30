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

/// About a microsecond, on any machine: a port nothing listens at.
pub fn pause() {
    // SAFETY: reading it has no effect.
    unsafe { asm!("in al, 0x80", out("al") _, options(nomem, nostack, preserves_flags)) };
}

/// A PCI function.
#[derive(Clone, Copy)]
pub struct Function(u32);

impl Function {
    fn select(self, offset: u32) {
        // SAFETY: PCI configuration mechanism 1, on the only CPU that runs.
        unsafe { asm!("out dx, eax", in("dx") 0xcf8u16, in("eax") 1 << 31 | self.0 | offset, options(nomem, nostack, preserves_flags)) };
    }

    /// A word of its configuration space.
    pub fn read(self, offset: u32) -> u32 {
        self.select(offset);
        let value;
        // SAFETY: as for `select`; only read.
        unsafe { asm!("in eax, dx", in("dx") 0xcfcu16, out("eax") value, options(nomem, nostack, preserves_flags)) };
        value
    }

    /// Set what it may do: answer at its addresses, and reach memory itself.
    pub fn allow(self, memory: bool, reach: bool) {
        // The status in the upper half is cleared by ones only.
        let now = self.read(4) & 0xffff & !6;
        self.select(4);
        // SAFETY: as for `select`; the command register of a disk's
        // controller that nobody else uses now.
        unsafe { asm!("out dx, eax", in("dx") 0xcfcu16, in("eax") now | u32::from(memory) << 1 | u32::from(reach) << 2, options(nomem, nostack, preserves_flags)) };
    }

    /// Class, subclass and programming interface.
    pub fn class(self) -> [u8; 3] {
        let [_, interface, subclass, class] = self.read(8).to_le_bytes();
        [class, subclass, interface]
    }
}

/// Every PCI function there is.
pub fn functions() -> impl Iterator<Item = Function> {
    (0..256u32 * 32).flat_map(|device| {
        let first = Function(device << 11);
        let many = match first.read(0) as u16 {
            0xffff => 0,
            _ if first.read(12) >> 16 & 0x80 != 0 => 8,
            _ => 1,
        };
        (0..many).map(move |function| Function(device << 11 | function << 8)).filter(|function| function.read(0) as u16 != 0xffff)
    })
}

pub fn halt() -> ! {
    loop {
        // SAFETY: nothing is left to do; interrupts are off already.
        unsafe { asm!("cli", "hlt", options(nomem, nostack)) };
    }
}
