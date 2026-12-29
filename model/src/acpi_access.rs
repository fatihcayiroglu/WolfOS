//! What the firmware's programs may reach of the machine while WolfOS runs
//! them to read its sensors (ADR-0478). They were written for a system that
//! gives them everything; here they get what sensors need, and nothing that
//! the kernel or one of its drivers holds.

/// The ports of this machine that are not at a fixed place.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Ports {
    /// First ports of the PM1 event and control blocks, 0 for none.
    pub power: [u16; 4],
    /// Where firmware is asked to do something: a wrong byte there is an
    /// order to code nobody can stop.
    pub smi: u16,
    /// Data and command port of the embedded controller.
    pub controller: Option<(u16, u16)>,
}

/// Neither read nor written: reading some of them already takes something
/// away, and others are an address and a value that belong together.
const CLOSED: [(u16, u16); 6] = [
    // The keyboard controller, but not port 0x61 between its two.
    (0x60, 0x60),
    (0x64, 0x64),
    // The clock and its memory.
    (0x70, 0x77),
    // The old disk controllers.
    (0x170, 0x177),
    (0x1f0, 0x1f7),
    // PCI configuration space, and the reset register among it.
    (0xcf8, 0xcff),
];

/// Read only: DMA, interrupt controllers, timer, speaker, serial port and
/// the display's registers.
const HELD: [(u16, u16); 10] = [
    (0x00, 0x0f),
    (0x20, 0x21),
    (0x40, 0x43),
    (0x61, 0x61),
    (0x81, 0x92),
    (0xa0, 0xa1),
    (0xc0, 0xdf),
    (0x3c0, 0x3df),
    (0x3f8, 0x3ff),
    (0x4d0, 0x4d1),
];

/// Whether `bytes` ports from `port` on may be read, or written.
pub fn port(ports: &Ports, port: u64, bytes: u8, write: bool) -> bool {
    let Some(last) = port.checked_add(u64::from(bytes.max(1)) - 1).filter(|&last| last <= 0xffff) else { return false };
    let meets = |from: u16, to: u16| port <= to.into() && last >= from.into();
    if CLOSED.iter().any(|&(from, to)| meets(from, to)) {
        return false;
    }
    if ports.controller.is_some_and(|(data, command)| meets(data, data) || meets(command, command)) {
        return false;
    }
    let power = ports.power.iter().any(|&first| first != 0 && meets(first, first.saturating_add(3)));
    let smi = ports.smi != 0 && meets(ports.smi, ports.smi);
    !write || !power && !smi && !HELD.iter().any(|&(from, to)| meets(from, to))
}

/// The data and the command port an embedded controller's `_CRS` names: its
/// first two port descriptors, of one port each.
pub fn controller_ports(resources: &[u8]) -> Option<(u16, u16)> {
    let (mut at, mut found) = (0, [0u16; 2]);
    let mut count = 0;
    while count < 2 {
        let tag = *resources.get(at)?;
        let word = |offset: usize| Some(u16::from_le_bytes([*resources.get(at + offset)?, *resources.get(at + offset + 1)?]));
        if tag & 0x80 != 0 {
            at += 3 + usize::from(word(1)?);
            continue;
        }
        let first = match tag >> 3 {
            // I/O port, and fixed I/O port.
            0x08 => Some(word(2)?),
            0x09 => Some(word(1)?),
            // The end.
            0x0f => return None,
            _ => None,
        };
        if let Some(first) = first {
            found[count] = first;
            count += 1;
        }
        at += 1 + usize::from(tag & 7);
    }
    (found[0] != 0 && found[1] != 0 && found[0] != found[1]).then_some((found[0], found[1]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAPTOP: Ports = Ports { power: [0x1800, 0, 0x1804, 0], smi: 0xb2, controller: Some((0x62, 0x66)) };

    #[test]
    fn what_the_kernel_holds_is_out_of_reach() {
        for closed in [0x60, 0x64, 0x70, 0x71, 0x1f0, 0xcf8, 0xcf9, 0xcfc, 0x62, 0x66] {
            assert!(!port(&LAPTOP, closed, 1, false) && !port(&LAPTOP, closed, 1, true), "{closed:#x}");
        }
        for held in [0x20, 0x43, 0x61, 0xa1, 0x3f8, 0xb2, 0x1800, 0x1804, 0x1805] {
            assert!(port(&LAPTOP, held, 1, false) && !port(&LAPTOP, held, 1, true), "{held:#x}");
        }
        // The debug port, chipset registers and super I/O chips.
        for open in [0x80, 0x2e, 0x4e, 0x68, 0x1854, 0xe0] {
            assert!(port(&LAPTOP, open, 1, true), "{open:#x}");
        }
        // Without a controller its ports are any others.
        assert!(port(&Ports::default(), 0x62, 1, true));
    }

    #[test]
    fn a_wide_access_reaches_no_neighbour() {
        assert!(!port(&LAPTOP, 0x5e, 4, false));
        assert!(port(&LAPTOP, 0x5c, 4, false));
        assert!(!port(&LAPTOP, 0x17fe, 4, true));
        assert!(port(&LAPTOP, 0xffff, 1, false));
        for beyond in [(0xffff, 2), (0x1_0000, 1), (u64::MAX, 4)] {
            assert!(!port(&LAPTOP, beyond.0, beyond.1, false));
        }
    }

    #[test]
    fn a_controllers_ports_are_read_from_its_resources() {
        // IO (Decode16, 0x62, 0x62, 0, 1), the same with 0x66, end.
        let two = [0x47, 1, 0x62, 0, 0x62, 0, 0, 1, 0x47, 1, 0x66, 0, 0x66, 0, 0, 1, 0x79, 0];
        assert_eq!(controller_ports(&two), Some((0x62, 0x66)));
        // After a memory range and an interrupt, as fixed ports.
        let mixed = [0x86, 1, 0, 9, 0x22, 1, 0, 0x4b, 0x62, 0, 1, 0x4b, 0x66, 0, 1, 0x79, 0];
        assert_eq!(controller_ports(&mixed), Some((0x62, 0x66)));
        for short in 0..16 {
            assert_eq!(controller_ports(&two[..short]).is_some(), short >= 12, "{short}");
        }
        assert_eq!(controller_ports(&[0x79, 0]), None);
        assert_eq!(controller_ports(&[0x47, 1, 0x62, 0, 0x62, 0, 0, 1, 0x79, 0]), None);
    }
}
